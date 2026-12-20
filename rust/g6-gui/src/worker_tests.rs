//! Tests of `worker`.

use super::*;
use crate::sample;
use g6_proto::commands::static_colour;

#[test]
fn a_read_with_no_answers_is_not_a_status() {
    assert!(status_of(DeviceStatus::default()).is_err());
    assert!(status_of(sample::live_status()).is_ok());
    let only_firmware = DeviceStatus {
        firmware: Some("1".into()),
        ..DeviceStatus::default()
    };
    assert!(status_of(only_firmware).is_ok());
}

fn w(setting: Setting, val: Val) -> Cmd {
    Cmd::Write(Write {
        setting,
        val,
        target: Target::Hid(Action::Eq(true)),
        on: None,
    })
}

#[test]
fn a_newer_write_replaces_the_waiting_one_and_reads_merge() {
    let mut q = Queue::default();
    q.add(Cmd::Read { user: false });
    q.add(w(Setting::Sbx, Val::On(true)));
    q.add(w(Setting::ScoutMode, Val::On(true)));
    q.add(w(Setting::Sbx, Val::On(true)));
    q.add(Cmd::Read { user: true });
    let order: Vec<Setting> = q.writes.iter().map(|w| w.setting).collect();
    assert_eq!(order, [Setting::ScoutMode, Setting::Sbx]);
    assert!(q.user);
}

#[test]
fn a_usb_write_is_refused() {
    use g6_proto::model::Channels;
    use g6_proto::plan::Volume;
    let usb = Action::PlaybackVolume(Volume {
        percent: 50,
        channels: Channels::default(),
    });
    assert!(reports_of(&usb).is_err());
    assert_eq!(reports_of(&Action::Eq(true)).unwrap().len(), 2);
}

/// A G6 whose per-output memory holds an EQ switch, and that records what it is sent.
struct Remembers {
    sent: Vec<HidReport>,
    asked: Option<(Option<String>, Output)>,
    /// The next reads answer Headphones, as a G6 settling after a write might (the live sample is on Speakers).
    wrong_reads: usize,
    /// The next reads find the G6 silent.
    failed_reads: usize,
}

impl Device for Remembers {
    fn send(&mut self, _w: &Write, r: &[HidReport]) -> Result<(), String> {
        self.sent.extend_from_slice(r);
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        if self.failed_reads > 0 {
            self.failed_reads -= 1;
            return Err(NO_ANSWER.into());
        }
        let mut s = sample::live_status();
        if self.wrong_reads > 0 {
            self.wrong_reads -= 1;
            s.output = Some("Headphones".into());
        } else if self.asked.is_some() {
            s.output = Some("Headphones".into());
        }
        Ok(s)
    }
    fn output_now(&mut self) -> Option<Output> {
        Some(if self.asked.is_some() {
            Output::Headphones
        } else {
            Output::Speakers
        })
    }
    fn output_pause(&mut self, _: Duration) {}
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
    fn output_memory(&mut self, before: &DeviceStatus, target: Output) -> Option<OutputSettings> {
        self.asked = Some((before.output.clone(), target));
        Some(OutputSettings {
            eq: Some(true),
            ..OutputSettings::default()
        })
    }
}

#[test]
fn spdif_direct_on_turns_direct_off_when_it_was_on() {
    // the live sample has Direct mode on
    assert_eq!(sample::live_status().direct_mode, Some(true));
    let mut dev = Remembers {
        sent: Vec::new(),
        asked: None,
        wrong_reads: 0,
        failed_reads: 0,
    };
    let mut q = Queue::default();
    q.add(Cmd::Write(Write {
        setting: Setting::SpdifDirect,
        val: Val::On(true),
        target: Target::Hid(Action::SpdifOutDirectMode(true)),
        on: None,
    }));
    serve(&mut dev, &q);
    let mut want = g6_proto::commands::spdif_direct(true);
    want.extend(g6_proto::commands::direct_mode(false));
    assert_eq!(dev.sent, want);
}

/// A G6 with Linux's ALSA clock source: records each follow, and fails it when told to.
struct Clocked {
    sent: Vec<HidReport>,
    follows: Vec<bool>,
    fail: Option<String>,
    /// What the G6s read before the clock follows: how many, and Direct mode now.
    checks: (Option<usize>, Option<bool>),
    /// Direct mode answers given first, in order, before `checks.1`.
    reads: Vec<Option<bool>>,
    asked: usize,
    /// The Direct mode each heal after a read was asked with.
    heals: Vec<Option<bool>>,
}

impl Device for Clocked {
    fn send(&mut self, _w: &Write, r: &[HidReport]) -> Result<(), String> {
        self.sent.extend_from_slice(r);
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        Ok(sample::live_status())
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
    fn follow_clock(&mut self, direct: bool) -> Result<(), g6_osaudio::clock::ClockError> {
        self.follows.push(direct);
        self.fail
            .clone()
            .map_or(Ok(()), |e| Err(g6_osaudio::clock::ClockError::not_set(e)))
    }
    fn hid_g6_count(&mut self) -> Option<usize> {
        self.checks.0
    }
    fn heal_clock(&mut self, direct: Option<bool>) -> Option<String> {
        self.heals.push(direct);
        None
    }
    fn direct_mode_now(&mut self) -> Option<bool> {
        self.asked += 1;
        if !self.reads.is_empty() {
            return self.reads.remove(0);
        }
        // with nothing set, a G6 that took the Direct mode it was last sent
        self.checks.1.or_else(|| {
            if self.sent.ends_with(&g6_proto::commands::direct_mode(true)) {
                Some(true)
            } else if self.sent.ends_with(&g6_proto::commands::direct_mode(false)) {
                Some(false)
            } else {
                None
            }
        })
    }
}

fn direct_write(setting: Setting, action: Action, on: bool) -> Queue {
    let mut q = Queue::default();
    q.add(Cmd::Write(Write {
        setting,
        val: Val::On(on),
        target: Target::Hid(action),
        on: None,
    }));
    q
}

#[test]
fn the_clock_source_follows_direct_mode_after_the_g6() {
    let mut dev = Clocked {
        sent: Vec::new(),
        follows: Vec::new(),
        fail: None,
        checks: (Some(1), None),
        reads: Vec::new(),
        asked: 0,
        heals: Vec::new(),
    };
    let r = serve(
        &mut dev,
        &direct_write(Setting::DirectMode, Action::DirectMode(true), true),
    );
    assert!(r.writes[0].result.is_ok());
    assert_eq!(dev.sent, g6_proto::commands::direct_mode(true));
    assert_eq!(dev.follows, [true]);
    serve(
        &mut dev,
        &direct_write(Setting::DirectMode, Action::DirectMode(false), false),
    );
    assert_eq!(dev.follows, [true, false]);
    // S/PDIF-out Direct turns Direct mode off (the live sample has it on): the clock goes back to DSP
    serve(
        &mut dev,
        &direct_write(Setting::SpdifDirect, Action::SpdifOutDirectMode(true), true),
    );
    assert_eq!(dev.follows, [true, false, false]);
    // anything else leaves it alone
    serve(&mut dev, &direct_write(Setting::Eq, Action::Eq(true), true));
    assert_eq!(dev.follows.len(), 3);
}

#[test]
fn a_clock_source_that_does_not_follow_is_said_apart_from_the_write() {
    let mut dev = Clocked {
        sent: Vec::new(),
        follows: Vec::new(),
        fail: Some("the G6's ALSA card 3 has no 'Speaker Clock Source' control".into()),
        checks: (Some(1), None),
        reads: Vec::new(),
        asked: 0,
        heals: Vec::new(),
    };
    let r = serve(
        &mut dev,
        &direct_write(Setting::DirectMode, Action::DirectMode(true), true),
    );
    // the Direct mode write went out; the clock source is said apart
    assert!(r.writes[0].result.is_ok());
    let e = r.writes[0].follow_up.clone().unwrap();
    assert!(
        e.starts_with("Direct mode was turned on on the G6, but the clock source was not set to 'Stereo Direct'"),
        "{e}"
    );
    assert_eq!(dev.sent, g6_proto::commands::direct_mode(true));
}

/// The owner's bug: right after turning Direct mode on the G6 still answered "off" for a moment, and the clock was
/// left on DSP Clock. It is asked again until it settles.
#[test]
fn a_g6_still_settling_is_asked_again_before_the_clock_follows() {
    let mut dev = Clocked {
        sent: Vec::new(),
        follows: Vec::new(),
        fail: None,
        checks: (Some(1), Some(true)),
        reads: vec![Some(false), Some(false)],
        asked: 0,
        heals: Vec::new(),
    };
    let r = serve(
        &mut dev,
        &direct_write(Setting::DirectMode, Action::DirectMode(true), true),
    );
    assert_eq!(dev.asked, 3);
    assert_eq!(dev.follows, [true]);
    assert_eq!(r.writes[0].follow_up, None);
    // one that never settles is left alone after the last ask
    let mut dev = Clocked {
        sent: Vec::new(),
        follows: Vec::new(),
        fail: None,
        checks: (Some(1), Some(false)),
        reads: Vec::new(),
        asked: 0,
        heals: Vec::new(),
    };
    let r = serve(
        &mut dev,
        &direct_write(Setting::DirectMode, Action::DirectMode(true), true),
    );
    assert_eq!(dev.asked, g6_osaudio::clock::POLL_TRIES);
    assert!(dev.follows.is_empty());
    assert!(r.writes[0].follow_up.is_some());
}

#[test]
fn two_g6s_or_a_direct_mode_that_did_not_take_leave_the_clock_alone() {
    for (checks, says) in [
        ((Some(2), Some(true)), "2 G6s are connected"),
        (
            (Some(1), Some(false)),
            "the G6 reads Direct mode off right after it was turned on",
        ),
    ] {
        let mut dev = Clocked {
            sent: Vec::new(),
            follows: Vec::new(),
            fail: None,
            checks,
            reads: Vec::new(),
            asked: 0,
            heals: Vec::new(),
        };
        let r = serve(
            &mut dev,
            &direct_write(Setting::DirectMode, Action::DirectMode(true), true),
        );
        assert!(dev.follows.is_empty());
        assert_eq!(dev.sent, g6_proto::commands::direct_mode(true));
        let e = r.writes[0].follow_up.clone().unwrap();
        assert!(e.contains(says), "{e}");
    }
}

#[test]
fn an_output_switch_writes_back_what_was_kept_for_the_output() {
    let mut dev = Remembers {
        sent: Vec::new(),
        asked: None,
        wrong_reads: 0,
        failed_reads: 0,
    };
    let mut q = Queue::default();
    q.add(Cmd::Write(Write {
        setting: Setting::Output,
        val: Val::Int(1),
        target: Target::Hid(Action::SetOutput(Output::Headphones)),
        on: None,
    }));
    serve(&mut dev, &q);
    // the memory was handed the read made before the switch
    let before = sample::live_status().output;
    assert_eq!(dev.asked, Some((before, Output::Headphones)));
    let mut want = g6_proto::commands::select_output(Output::Headphones);
    want.extend(g6_proto::commands::eq_switch(true));
    want.extend(g6_proto::commands::eq_switch(true));
    assert_eq!(dev.sent, want);
}

#[test]
fn the_output_left_is_reread_if_the_jack_moved_during_the_full_status() {
    assert_eq!(sample::live_status().output.as_deref(), Some("Speakers"));
    let mut dev = Remembers {
        sent: Vec::new(),
        asked: None,
        // The first read before the switch answers wrongly.
        wrong_reads: 1,
        failed_reads: 0,
    };
    let mut q = Queue::default();
    q.add(Cmd::Write(Write {
        setting: Setting::Eq,
        val: Val::On(true),
        target: Target::Hid(Action::Eq(true)),
        on: None,
    }));
    q.add(Cmd::Write(Write {
        setting: Setting::Output,
        val: Val::Int(1),
        target: Target::Hid(Action::SetOutput(Output::Headphones)),
        on: None,
    }));
    serve(&mut dev, &q);
    assert_eq!(
        dev.asked,
        Some((Some("Speakers".into()), Output::Headphones))
    );
}

/// A G6 that leaves the output unanswered for its first reads after a write.
struct Settling {
    status: DeviceStatus,
    quiet_reads: usize,
    reads: usize,
    os_writes: Vec<OsWrite>,
}

impl Device for Settling {
    fn send(&mut self, _w: &Write, _r: &[HidReport]) -> Result<(), String> {
        self.status.output = Some("Headphones".into());
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, os: &OsWrite) -> Result<(), String> {
        self.os_writes.push(os.clone());
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        self.reads += 1;
        let mut s = self.status.clone();
        if self.reads <= self.quiet_reads {
            s.output = None;
        }
        Ok(s)
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
}

fn switch_to_headphones() -> Queue {
    let mut q = Queue::default();
    q.add(Cmd::Write(Write {
        setting: Setting::Output,
        val: Val::Int(1),
        target: Target::Hid(Action::Eq(true)),
        on: None,
    }));
    q
}

#[test]
fn a_read_back_without_the_output_is_read_again() {
    let mut dev = Settling {
        status: sample::live_status(),
        quiet_reads: 2,
        reads: 0,
        os_writes: Vec::new(),
    };
    let r = serve(&mut dev, &switch_to_headphones());
    assert_eq!(dev.reads, 3);
    assert!(dev.os_writes.is_empty());
    assert_eq!(r.status.unwrap().output.as_deref(), Some("Headphones"));
}

#[test]
fn a_g6_that_never_answers_the_output_is_asked_only_a_few_times() {
    let mut dev = Settling {
        status: sample::live_status(),
        quiet_reads: usize::MAX,
        reads: 0,
        os_writes: Vec::new(),
    };
    let r = serve(&mut dev, &switch_to_headphones());
    assert_eq!(dev.reads, 1 + SETTLE_TRIES);
    assert!(r.status.unwrap().output.is_none());
}

#[test]
fn a_windows_mixer_write_goes_to_the_os_and_not_to_hid() {
    let mut dev = Settling {
        status: sample::live_status(),
        quiet_reads: 0,
        reads: 0,
        os_writes: Vec::new(),
    };
    let os = OsWrite::EndpointVolume {
        flow: g6_osaudio::Flow::Playback,
        endpoint: None,
        percent: 42,
    };
    let mut q = Queue::default();
    q.add(Cmd::Write(Write {
        setting: Setting::MasterVolume,
        val: Val::Int(42),
        target: Target::Os(os.clone()),
        on: None,
    }));
    let r = serve(&mut dev, &q);
    assert_eq!(dev.os_writes, [os]);
    assert_eq!(r.writes.len(), 1);
    assert!(r.writes[0].result.is_ok());
}

#[test]
fn the_queue_keeps_the_last_effect_change_and_a_read_of_its_own() {
    let mut q = Queue::default();
    q.add(Cmd::Effect(pulsate([1, 2, 3])));
    q.add(Cmd::StopEffect { restore: true });
    assert_eq!(q.effect, Some(EffectChange::Stop { restore: true }));
    assert!(q.writes.is_empty());
    assert!(!q.read, "an effect command is not a read");
    q.add(Cmd::Read { user: false });
    assert!(q.read);
    assert_eq!(
        q.effect,
        Some(EffectChange::Stop { restore: true }),
        "a read keeps the effect change"
    );
}

/// Pulsate in the window's colour, as the Lighting page starts it.
fn pulsate(restore: [u8; 3]) -> EffectRun {
    EffectRun {
        effect: Effect::Pulsate,
        period: Effect::Pulsate.default_period(),
        rgb: Some((0, 200, 255)),
        restore,
    }
}

fn cycle() -> EffectRun {
    EffectRun {
        effect: Effect::Cycle,
        period: Effect::Cycle.default_period(),
        rgb: None,
        restore: [1, 2, 3],
    }
}

/// A new period keeps the effect's place in its round: half a Pulsate round in, a doubled period is still half
/// a round in (twice the seconds), and another effect starts from its beginning.
#[test]
fn a_new_period_keeps_the_phase_of_the_running_effect() {
    let start = Instant::now();
    let now = at(start, 1.0);
    let old = Effector::new(pulsate([1, 2, 3]), start);
    let slower = EffectRun {
        period: 4.0,
        ..pulsate([1, 2, 3])
    };
    let e = Effector::replacing(&old, slower, now);
    assert_eq!(now.duration_since(e.start).as_secs_f64(), 2.0);
    let faster = EffectRun {
        period: 1.0,
        ..pulsate([1, 2, 3])
    };
    let e = Effector::replacing(&old, faster, now);
    assert_eq!(now.duration_since(e.start).as_secs_f64(), 0.5);
    // A long run: 1,000,000 s in, the place in the round is what is kept, and the start is not pushed back
    // past what the clock can say.
    let long = Effector::new(pulsate([1, 2, 3]), start);
    let later = at(start, 1_000_000.5);
    let e = Effector::replacing(&long, slower, later);
    assert_eq!(later.duration_since(e.start).as_secs_f64(), 1.0);
    let huge = EffectRun {
        period: 1e300,
        ..pulsate([1, 2, 3])
    };
    let e = Effector::replacing(&long, huge, later);
    assert!(e.start <= later);
    // Another effect begins at its start.
    let e = Effector::replacing(&old, cycle(), now);
    assert_eq!(e.start, now);
}

/// The clock reading `t` seconds after `start`.
fn at(start: Instant, t: f64) -> Instant {
    start + Duration::from_secs_f64(t)
}

/// The same reading as the effect sees it: seconds since `start`. Taken back through the duration so a frame's
/// time is the loop's own rather than this test's.
fn seconds(start: Instant, now: Instant) -> f64 {
    now.saturating_duration_since(start).as_secs_f64()
}

#[test]
fn a_frame_is_the_cli_s_frame_for_the_effect() {
    let start = Instant::now();
    for (effect, period, rgb) in [
        (Effect::Pulsate, 2.0, Some((0, 200, 255))),
        (Effect::Pulsate, 2.0, None),
        (Effect::Cycle, 6.0, None),
    ] {
        let run = EffectRun {
            effect,
            period,
            rgb,
            restore: [0, 0, 0],
        };
        let mut e = Effector::new(run, start);
        for t in [0.0, 0.4, 1.5] {
            let now = at(start, t);
            let reports = e.reports(now, 0.0).unwrap();
            let (r, g, b, br) =
                effect_frame(effect, seconds(start, now), period, rgb, None).unwrap();
            let want = colour_frame(r.into(), g.into(), b.into(), br.into()).unwrap();
            assert_eq!(reports, want, "{effect:?} at {t} s");
        }
    }
}

#[test]
fn music_follows_the_peak_and_fades_as_the_cli_does() {
    let start = Instant::now();
    let run = EffectRun {
        effect: Effect::Music,
        period: Effect::Music.default_period(),
        rgb: None,
        restore: [0, 0, 0],
    };
    let mut e = Effector::new(run, start);
    let mut follower = LevelFollower::default();
    let mut brightness = Vec::new();
    // Full scale, then silence: the light starts at full and fades off rather than cutting.
    for (k, peak) in [1.0_f64, 1.0, 0.0, 0.0, 0.0, 0.0].into_iter().enumerate() {
        let now = at(start, k as f64 * FRAME_INTERVAL_S);
        let reports = e.reports(now, peak).unwrap();
        let level = follower.update(level_to_brightness(peak, MUSIC_FLOOR_DB), FRAME_INTERVAL_S);
        let (r, g, b, br) = effect_frame(
            Effect::Music,
            seconds(start, now),
            run.period,
            None,
            Some(level),
        )
        .unwrap();
        assert_eq!(
            reports,
            colour_frame(r.into(), g.into(), b.into(), br.into()).unwrap()
        );
        brightness.push(br);
    }
    assert_eq!(brightness[0], 255, "a full peak lights the whole light");
    assert!(
        brightness[2..].windows(2).all(|w| w[1] < w[0]),
        "the peak fades instead of cutting: {brightness:?}"
    );
    // Silence on its own is dark.
    let mut silent = Effector::new(run, start);
    let reports = silent.reports(start, 0.0).unwrap();
    let (r, g, b, br) = effect_frame(Effect::Music, 0.0, run.period, None, Some(0.0)).unwrap();
    assert_eq!(br, 0);
    assert_eq!(
        reports,
        colour_frame(r.into(), g.into(), b.into(), br.into()).unwrap()
    );
}

/// A frame that is already due waits behind a command: frames running late must not starve a stop.
#[test]
fn a_waiting_command_goes_before_a_frame_that_is_due() {
    let (tx, rx) = mpsc::channel();
    let mut rx = Inbox::new(&rx);
    let late = Effector::new(cycle(), Instant::now() - Duration::from_secs(1));
    tx.send(Cmd::StopEffect { restore: true }).unwrap();
    assert!(matches!(
        next_wake(&mut rx, Some(&late), None),
        Wake::Cmd(Cmd::StopEffect { restore: true })
    ));
    assert!(matches!(next_wake(&mut rx, Some(&late), None), Wake::Frame));
    drop(tx);
    assert!(matches!(
        next_wake(&mut rx, Some(&late), None),
        Wake::HungUp
    ));
}

/// The output query goes out only where it can't make a frame late: with room for it before the next one, or once it
/// has waited a whole interval behind frames that run late.
#[test]
fn a_check_during_an_effect_waits_for_room_between_frames() {
    let now = Instant::now();
    let ms = Duration::from_millis;
    let first = |check, frame| check_first(check, frame, now);
    assert!(!first(Some(now), now), "a frame that is due goes first");
    assert!(first(Some(now - WATCH_EVERY), now), "put off for too long");
    assert!(first(Some(now), now + HELD_WAIT), "there is room");
    assert!(!first(Some(now), now + HELD_WAIT - ms(1)), "too close");
    assert!(!first(Some(now + ms(1)), now + HELD_WAIT * 2), "not due");
    assert!(!first(None, now + HELD_WAIT * 2));
    // without an effect the check is waited for
    let (_tx, rx) = mpsc::channel::<Cmd>();
    let at = Instant::now() + ms(20);
    let wake = next_wake(&mut Inbox::new(&rx), None, Some(at));
    assert!(matches!(wake, Wake::Check));
    assert!(Instant::now() >= at);
}

#[test]
fn a_late_frame_skips_the_ones_it_missed() {
    let start = Instant::now();
    let mut e = Effector::new(cycle(), start);
    let first = e.reports(start, 0.0).unwrap();
    assert_eq!(e.next_due(), at(start, FRAME_INTERVAL_S));
    // Just over half a second of status read: one frame goes out at that reading, and the next is due one
    // interval later, so the fifteen frames that were missed are not sent back to back.
    let late = at(start, 0.51);
    let reports = e.reports(late, 0.0).unwrap();
    assert_ne!(reports, first);
    assert_eq!(e.next_due(), at(start, 16.0 * FRAME_INTERVAL_S));
    assert!(e.next_due() > late);
}

/// What the loop did, one message each, in order.
#[derive(Debug)]
enum Seen {
    Send(Write, Vec<HidReport>),
    Frame(Vec<HidReport>),
    EndFrames,
    Read,
}

impl Seen {
    fn what(&self) -> &'static str {
        match self {
            Seen::Send(..) => "a write",
            Seen::Frame(_) => "a frame",
            Seen::EndFrames => "the end of the frames",
            Seen::Read => "a status read",
        }
    }
}

/// A G6 that records what it is asked to do.
struct Recorder {
    seen: Sender<Seen>,
    status: DeviceStatus,
    /// Frames fail, as they do when the G6 is unplugged.
    frame_fails: bool,
    /// How many more reads put a format probe off.
    put_off: usize,
}

impl Recorder {
    fn seen(&self, s: Seen) {
        let _ = self.seen.send(s);
    }
}

impl Device for Recorder {
    fn send(&mut self, w: &Write, reports: &[HidReport]) -> Result<(), String> {
        self.seen(Seen::Send(w.clone(), reports.to_vec()));
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        self.seen(Seen::Read);
        Ok(self.status.clone())
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, reports: &[HidReport]) -> Result<(), String> {
        if self.frame_fails {
            return Err("No G6 could be found.".into());
        }
        self.seen(Seen::Frame(reports.to_vec()));
        Ok(())
    }
    fn end_frames(&mut self) {
        self.seen(Seen::EndFrames);
    }
    fn formats_put_off(&mut self) -> bool {
        let was = self.put_off > 0;
        self.put_off = self.put_off.saturating_sub(1);
        was
    }
}

/// A worker loop on a thread of its own, with a recording fake, driven by commands.
struct Rig {
    cmds: Sender<Cmd>,
    seen: Receiver<Seen>,
    results: Receiver<ReadResult>,
    thread: thread::JoinHandle<()>,
}

/// How long a test waits for the loop: generous, so a slow machine doesn't fail it.
const LONG: Duration = Duration::from_secs(10);

fn rig(frame_fails: bool) -> Rig {
    rig_with(frame_fails, 0)
}

fn rig_with(frame_fails: bool, put_off: usize) -> Rig {
    let (cmds, rx) = mpsc::channel::<Cmd>();
    let (seen_tx, seen) = mpsc::channel::<Seen>();
    let (res_tx, results) = mpsc::channel::<ReadResult>();
    let mut dev = Recorder {
        seen: seen_tx,
        status: sample::live_status(),
        frame_fails,
        put_off,
    };
    let thread = thread::spawn(move || {
        let peak = Peak::default();
        run(&mut dev, &rx, &peak, &mut |r| {
            let _ = res_tx.send(r);
        });
    });
    Rig {
        cmds,
        seen,
        results,
        thread,
    }
}

impl Rig {
    /// The next thing the loop did.
    fn next(&self) -> Seen {
        self.seen.recv_timeout(LONG).expect("the loop got there")
    }

    /// The next thing that isn't a frame: one may be in flight when a command is sent.
    fn next_besides_frames(&self) -> Seen {
        loop {
            let s = self.next();
            if !matches!(s, Seen::Frame(_)) {
                return s;
            }
        }
    }

    /// The next frame.
    fn frame(&self) -> Vec<HidReport> {
        match self.next() {
            Seen::Frame(r) => r,
            other => panic!("expected a frame, got {}", other.what()),
        }
    }

    /// Closes the window, and returns everything the loop did on the way out (frames included).
    fn close(self) -> Vec<Seen> {
        let Rig {
            cmds,
            seen,
            results,
            thread,
        } = self;
        drop(cmds);
        drop(results);
        thread.join().expect("the worker thread ended");
        let mut out = Vec::new();
        while let Ok(s) = seen.try_recv() {
            out.push(s);
        }
        out
    }
}

/// Everything the loop did but the frames.
fn no_frames(seen: Vec<Seen>) -> Vec<Seen> {
    seen.into_iter()
        .filter(|s| !matches!(s, Seen::Frame(_)))
        .collect()
}

#[test]
fn update_drain_waits_for_the_queued_write_and_effect_restore() {
    let (mut worker, commands, finish) = Worker::idle_with_completion();
    let (seen, events) = mpsc::channel();
    let (read, results) = mpsc::channel();
    let thread = thread::spawn(move || {
        let mut device = Recorder {
            seen,
            status: sample::live_status(),
            frame_fails: false,
            put_off: 0,
        };
        run(&mut device, &commands, &Peak::default(), &mut |r| {
            let _ = read.send(r);
        });
        drop(device);
        finish.send(()).unwrap();
    });
    assert!(worker.ask(Cmd::Effect(pulsate([9, 8, 7]))));
    assert!(matches!(events.recv_timeout(LONG).unwrap(), Seen::Frame(_)));
    assert!(worker.ask(w(Setting::Sbx, Val::On(true))));
    worker.drain_for_update();
    assert!(!worker.ask(Cmd::Read { user: true }));
    let r = results.recv_timeout(LONG).unwrap();
    assert_eq!(r.writes.len(), 1);
    assert!(r.writes[0].result.is_ok());
    thread.join().unwrap();
    assert!(worker.update_drained());
    assert!(
        worker.stop(),
        "a drained worker finished before the lock is released"
    );
    let events = no_frames(events.try_iter().collect());
    assert!(
        matches!(events.as_slice(), [Seen::Send(write, _), Seen::Read, Seen::EndFrames, Seen::Send(restore, _)]
        if write.setting == Setting::Sbx && restore.val == rgb_val([9, 8, 7])),
        "{events:?}"
    );
}

#[test]
fn a_put_off_format_probe_gets_a_read_of_its_own_after_the_first() {
    let rig = rig_with(false, 1);
    rig.cmds.send(Cmd::Read { user: true }).unwrap();
    let first = rig.results.recv_timeout(LONG).expect("the first read");
    assert!(first.user);
    let second = rig.results.recv_timeout(LONG).expect("the probe's read");
    assert!(!second.user, "not announced");
    assert!(matches!(rig.next(), Seen::Read));
    assert!(matches!(rig.next(), Seen::Read));
    assert!(rig.close().is_empty(), "one more read, then nothing");
}

#[test]
fn an_effect_sends_frames_without_a_status_read() {
    let rig = rig(false);
    rig.cmds.send(Cmd::Effect(pulsate([9, 8, 7]))).unwrap();
    let first = rig.frame();
    assert_eq!(first.len(), 3, "a frame is the CLI's three reports");
    let second = rig.frame();
    assert_ne!(second, first, "the frames keep coming");
    // Two frames in a row, and no status read in between: an effect is not a write.
    rig.cmds.send(Cmd::StopEffect { restore: false }).unwrap();
    match rig.next_besides_frames() {
        Seen::EndFrames => {}
        other => panic!("expected the frames to end, got {}", other.what()),
    }
    // `restore: false` sends nothing more: the next thing the device sees is the read asked for here.
    rig.cmds.send(Cmd::Read { user: false }).unwrap();
    match rig.next() {
        Seen::Read => {}
        other => panic!("expected the read asked for, got {}", other.what()),
    }
    assert!(rig.close().is_empty(), "the device was asked nothing else");
}

#[test]
fn a_stop_with_restore_sends_the_run_s_colour_after_the_last_frame() {
    let rig = rig(false);
    rig.cmds.send(Cmd::Effect(pulsate([9, 8, 7]))).unwrap();
    let _ = rig.frame();
    rig.cmds.send(Cmd::StopEffect { restore: true }).unwrap();
    match rig.next_besides_frames() {
        Seen::EndFrames => {}
        other => panic!("expected the frames to end, got {}", other.what()),
    }
    match rig.next() {
        Seen::Send(w, reports) => {
            assert_eq!(w.setting, Setting::Colour);
            assert_eq!(w.val, rgb_val([9, 8, 7]));
            assert_eq!(reports, static_colour(9, 8, 7).unwrap());
        }
        other => panic!("expected the restore write, got {}", other.what()),
    }
    assert!(
        rig.close().is_empty(),
        "the restore is the last thing sent, and a status read is not asked for"
    );
}

#[test]
fn a_write_during_an_effect_is_served_and_the_frames_resume() {
    let rig = rig(false);
    rig.cmds.send(Cmd::Effect(cycle())).unwrap();
    let _ = rig.frame();
    rig.cmds.send(w(Setting::Sbx, Val::On(true))).unwrap();
    match rig.next_besides_frames() {
        Seen::Send(w, reports) => {
            assert_eq!(w.setting, Setting::Sbx);
            assert_eq!(reports, reports_of(&Action::Eq(true)).unwrap());
        }
        other => panic!("expected the write, got {}", other.what()),
    }
    match rig.next() {
        Seen::Read => {}
        other => panic!("expected the turn's status read, got {}", other.what()),
    }
    let r = rig.results.recv_timeout(LONG).expect("the turn's result");
    assert_eq!(r.writes.len(), 1);
    assert!(r.writes[0].result.is_ok());
    assert!(r.effect_ended.is_none());
    // And the frames carry on where the read left them.
    let _ = rig.frame();
    rig.cmds.send(Cmd::StopEffect { restore: false }).unwrap();
    match rig.next_besides_frames() {
        Seen::EndFrames => {}
        other => panic!("expected the frames to end, got {}", other.what()),
    }
    assert!(rig.close().is_empty());
}

#[test]
fn the_window_closing_puts_the_colour_back_and_ends_the_thread() {
    let rig = rig(false);
    rig.cmds.send(Cmd::Effect(pulsate([1, 2, 3]))).unwrap();
    let _ = rig.frame();
    let seen = no_frames(rig.close());
    assert_eq!(seen.len(), 2, "the frames end and the colour goes back");
    assert!(matches!(seen[0], Seen::EndFrames));
    match &seen[1] {
        Seen::Send(w, reports) => {
            assert_eq!(w.setting, Setting::Colour);
            assert_eq!(w.val, rgb_val([1, 2, 3]));
            assert_eq!(reports, &static_colour(1, 2, 3).unwrap());
        }
        other => panic!("expected the restore write, got {}", other.what()),
    }
}

#[test]
fn a_frame_that_fails_ends_the_effect_and_says_why() {
    let rig = rig(true);
    rig.cmds.send(Cmd::Effect(cycle())).unwrap();
    let r = rig.results.recv_timeout(LONG).expect("the effect's end");
    let why = r.effect_ended.expect("the effect ended");
    assert!(why.starts_with("The lighting effect stopped:"), "{why}");
    assert!(why.contains("No G6 could be found."), "{why}");
    assert!(!r.user);
    assert!(r.writes.is_empty());
    assert!(r.status.is_ok(), "the end comes with a fresh read");
    // Nothing is put back (the G6 is gone) and no more frames come.
    let seen = no_frames(rig.close());
    assert_eq!(seen.len(), 2, "the frames end and the status is read once");
    assert!(matches!(seen[0], Seen::EndFrames));
    assert!(matches!(seen[1], Seen::Read));
}

#[test]
fn a_read_cut_short_by_quitting_is_no_read() {
    let s = DeviceStatus {
        firmware: Some("2.1".into()),
        output: Some("Speakers".into()),
        ..DeviceStatus::default()
    };
    assert!(finished_read(s.clone(), false).is_ok());
    assert!(finished_read(s, true).is_err());
}

/// A G6 that can be unplugged: `present` is shared with the test, and reads fail while it is out.
#[derive(Default)]
struct Pluggable {
    there: Arc<AtomicBool>,
    writes: Arc<std::sync::atomic::AtomicUsize>,
    silent: Arc<AtomicBool>,
    no_interface: Arc<AtomicBool>,
    pull_during_read: Arc<AtomicBool>,
    sampled: Option<PresenceSample>,
    sample_at: Option<Instant>,
    notifications: bool,
}

impl Device for Pluggable {
    fn send(&mut self, _w: &Write, _r: &[HidReport]) -> Result<(), String> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        self.sampled = Some(PresenceSample {
            state: if self.there.load(Ordering::SeqCst) {
                Presence::Listed
            } else {
                Presence::Absent
            },
            at: self.sample_at.unwrap_or_else(Instant::now),
        });
        if self.pull_during_read.swap(false, Ordering::SeqCst) {
            self.there.store(false, Ordering::SeqCst);
            return Err(NO_ANSWER.into());
        }
        if self.no_interface.load(Ordering::SeqCst) {
            return Err(STATUS_NOT_FOUND.into());
        }
        if self.silent.load(Ordering::SeqCst) {
            Err(NO_ANSWER.into())
        } else if self.there.load(Ordering::SeqCst) {
            Ok(sample::live_status())
        } else {
            Err("gone".into())
        }
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        if self.there.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err("unplugged while lighting".into())
        }
    }
    fn end_frames(&mut self) {}
    fn present(&mut self) -> Option<bool> {
        Some(self.there.load(Ordering::SeqCst))
    }
    fn listing(&mut self) -> Option<Listing> {
        Some(if !self.there.load(Ordering::SeqCst) {
            Listing::Absent
        } else if self.no_interface.load(Ordering::SeqCst) {
            Listing::NoInterface
        } else {
            Listing::Ready
        })
    }
    fn notifications_enabled(&self) -> bool {
        self.notifications
    }
    fn read_presence(&self) -> Option<PresenceSample> {
        self.sampled
    }
}

#[test]
fn an_unplug_and_a_replug_are_noticed_without_a_write() {
    let at = Instant::now();
    let mut dev = Pluggable {
        there: Arc::new(AtomicBool::new(true)),
        ..Default::default()
    };
    let mut known = Known::default();
    let mut watch = PresenceWatch::new(at);
    let first = read_quietly(&mut dev, &mut known);
    watch.deliver_at(at, first, false, &mut |_| {});
    dev.there.store(false, Ordering::SeqCst);
    let mut status = None;
    assert!(!watch.poll(
        &mut dev,
        &mut known,
        false,
        || at + PRESENCE_EVERY,
        &mut |r| status = Some(r.status)
    ));
    assert_eq!(status.unwrap().unwrap_err(), NO_DEVICE);
    dev.there.store(true, Ordering::SeqCst);
    assert!(watch.poll(
        &mut dev,
        &mut known,
        false,
        || at + PRESENCE_EVERY * 2,
        &mut |_| {}
    ));
    assert!(read_quietly(&mut dev, &mut known).status.is_ok());
    assert_eq!(dev.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn presence_checks_report_an_effect_after_a_quick_replug_and_a_disconnect_after_a_failed_read() {
    use crate::notices::{Notice, Notices, Observation};

    let at = Instant::now();
    let mut dev = Pluggable {
        there: Arc::new(AtomicBool::new(true)),
        notifications: true,
        ..Default::default()
    };
    let mut known = Known::default();
    let mut watch = PresenceWatch::new(at);
    watch.enabled = dev.notifications_enabled();
    let mut notes = Notices::default();
    let mut receive = |r: ReadResult| {
        let sample = r.presence.unwrap().sample();
        let notice = notes
            .observe(
                sample.at,
                true,
                Observation {
                    presence: Some(sample),
                    effect_failed: r.effect_ended.is_some(),
                    ..Default::default()
                },
            )
            .next();
        (r, notice)
    };
    let read =
        |dev: &mut Pluggable, known: &mut Known, watch: &mut PresenceWatch, at, stop_effect| {
            dev.sample_at = Some(at);
            let mut result = None;
            if stop_effect {
                stop_without_restore(
                    dev,
                    &mut None,
                    &mut |r| result = Some(r),
                    known,
                    "frame failed".into(),
                );
            } else {
                result = Some(read_quietly(dev, known));
            }
            let mut got = None;
            watch.deliver_at(at, result.unwrap(), false, &mut |r| got = Some(r));
            got.unwrap()
        };
    let poll = |dev: &mut Pluggable, known: &mut Known, watch: &mut PresenceWatch, at| {
        let mut got = None;
        let retry = watch.poll(dev, known, false, || at, &mut |r| got = Some(r));
        (got.unwrap(), retry)
    };
    assert_eq!(
        receive(read(&mut dev, &mut known, &mut watch, at, false)).1,
        None
    );
    dev.there.store(false, Ordering::SeqCst);
    let ended = read(&mut dev, &mut known, &mut watch, at, true);
    assert!(ended.effect_ended.is_some());
    assert_eq!(receive(ended).1, None);
    dev.there.store(true, Ordering::SeqCst);
    let back = watch.next;
    assert_eq!(back, at + PRESENCE_RECHECK);
    let (r, retry) = poll(&mut dev, &mut known, &mut watch, back);
    assert!(retry);
    assert_eq!(receive(r).1, None);
    assert_eq!(
        receive(read(&mut dev, &mut known, &mut watch, back, false)).1,
        None
    );
    for n in 1..=4 {
        let at = back + PRESENCE_RECHECK * n;
        assert_eq!(watch.next, at);
        assert_eq!(
            receive(poll(&mut dev, &mut known, &mut watch, at).0).1,
            (n == 4).then_some(Notice::EffectStopped)
        );
    }

    let failed_at = back + PRESENCE_SETTLE;
    dev.pull_during_read.store(true, Ordering::SeqCst);
    let r = read(&mut dev, &mut known, &mut watch, failed_at, false);
    let Some(PresenceReading::WithStatus(sample)) = r.presence else {
        panic!("missing status listing")
    };
    assert_eq!(sample.state, Presence::Listed);
    assert_eq!(sample.at, failed_at);
    assert_eq!(r.status.as_ref().unwrap_err(), NO_ANSWER);
    assert_eq!(receive(r).1, None);
    let absent = watch.next;
    assert_eq!(absent, failed_at + PRESENCE_RECHECK);
    let r = poll(&mut dev, &mut known, &mut watch, absent).0;
    assert!(matches!(r.presence, Some(PresenceReading::WithStatus(_))));
    assert_eq!(r.status.as_ref().unwrap_err(), NO_DEVICE);
    assert_eq!(receive(r).1, None);
    for n in 1..=4 {
        let at = absent + PRESENCE_RECHECK * n;
        assert_eq!(watch.next, at);
        assert_eq!(
            receive(poll(&mut dev, &mut known, &mut watch, at).0).1,
            (n == 4).then_some(Notice::Connection(false))
        );
    }
    dev.there.store(true, Ordering::SeqCst);
    let back = watch.next;
    let (r, retry) = poll(&mut dev, &mut known, &mut watch, back);
    assert!(retry);
    assert_eq!(receive(r).1, None);
    assert_eq!(
        receive(read(&mut dev, &mut known, &mut watch, back, false)).1,
        None
    );
    for n in 1..=4 {
        let at = back + PRESENCE_RECHECK * n;
        assert_eq!(watch.next, at);
        assert_eq!(
            receive(poll(&mut dev, &mut known, &mut watch, at).0).1,
            (n == 4).then_some(Notice::Connection(true))
        );
    }
}

#[test]
fn a_missing_interface_is_reported_once_and_remains_listed() {
    let at = Instant::now();
    let mut dev = Pluggable {
        there: Arc::new(AtomicBool::new(true)),
        ..Default::default()
    };
    let mut known = Known::default();
    let mut watch = PresenceWatch::new(at);
    let first = read_quietly(&mut dev, &mut known);
    watch.deliver_at(at, first, false, &mut |_| {});
    dev.no_interface.store(true, Ordering::SeqCst);
    let mut got = None;
    assert!(!watch.poll(
        &mut dev,
        &mut known,
        false,
        || at + PRESENCE_EVERY,
        &mut |r| got = Some(r)
    ));
    let r = got.take().unwrap();
    assert_eq!(r.status.unwrap_err(), STATUS_NOT_FOUND);
    assert!(matches!(
        r.presence,
        Some(PresenceReading::WithStatus(PresenceSample {
            state: Presence::Listed,
            ..
        }))
    ));
    assert!(!watch.poll(
        &mut dev,
        &mut known,
        false,
        || at + PRESENCE_EVERY * 2,
        &mut |_| panic!("duplicate status or idle sample")
    ));
    dev.no_interface.store(false, Ordering::SeqCst);
    assert!(watch.poll(
        &mut dev,
        &mut known,
        false,
        || at + PRESENCE_EVERY * 3,
        &mut |_| {}
    ));
    assert!(read_quietly(&mut dev, &mut known).status.is_ok());
}

#[test]
fn fast_checks_stop_after_settling_even_when_lighting_is_running() {
    let at = Instant::now();
    let mut watch = PresenceWatch::new(at);
    watch.enabled = true;
    watch.recheck(at);
    let mut dev = Pluggable {
        there: Arc::new(AtomicBool::new(true)),
        ..Default::default()
    };
    let mut known = Known::default();
    for n in 1..=4 {
        let sample_at = at + PRESENCE_RECHECK * n;
        assert_eq!(watch.due(true), Some(sample_at));
        assert!(
            !watch.poll(&mut dev, &mut known, true, || sample_at, &mut |r| {
                assert_eq!(r.presence.unwrap().sample().at, sample_at);
            })
        );
    }
    assert_eq!(watch.due(true), None);
    assert_eq!(
        watch.due(false),
        Some(at + PRESENCE_SETTLE + PRESENCE_EVERY)
    );
}

#[test]
fn failed_listings_fall_back_to_normal_polling_and_recover() {
    let at = Instant::now();
    let mut watch = PresenceWatch::new(at);
    watch.enabled = true;
    watch.last_sample = Some(at);
    watch.recheck(at);
    let first_failure = at + PRESENCE_RECHECK;
    let limit = first_failure + FAST_LISTING_FAILURE_LIMIT;
    let mut next = first_failure;
    while next < limit {
        watch.after_check(next, true, false);
        let following = watch.due(true).unwrap();
        assert!(following > next && following <= limit);
        next = following;
    }
    watch.after_check(limit, true, false);
    let next_normal = limit + PRESENCE_EVERY;
    assert_eq!(watch.due(true), Some(next_normal));
    watch.after_check(next_normal, false, false);
    let recovery = next_normal + PRESENCE_EVERY;
    assert_eq!(watch.due(true), Some(recovery));
    watch.after_check(recovery, false, true);
    assert_eq!(watch.due(true), Some(recovery + PRESENCE_RECHECK));
}

#[test]
fn a_gap_restarts_fast_checks_only_for_enabled_notifications() {
    let now = Instant::now();
    let mut watch = PresenceWatch::new(now);
    watch.recheck(now);
    assert_eq!(watch.next, now + PRESENCE_EVERY);
    watch.enabled = true;
    watch.last_sample = Some(now);
    watch.recheck(now);
    let resumed = now + PRESENCE_EVERY * 5;
    watch.after_check(resumed, true, true);
    assert_eq!(watch.next, resumed + PRESENCE_RECHECK);
    assert_eq!(watch.fast_until, resumed + PRESENCE_SETTLE);
}

fn output_write(to: Output) -> Cmd {
    Cmd::Write(Write {
        setting: Setting::Output,
        val: Val::Int(i64::from(to == Output::Headphones)),
        target: Target::Hid(Action::SetOutput(to)),
        on: None,
    })
}

fn settings(q: &Queue) -> Vec<Setting> {
    q.writes.iter().map(|w| w.setting).collect()
}

#[test]
fn no_write_is_merged_across_an_output_switch() {
    // Headphones, an EQ edit, then Speakers: the EQ stays between the two switches.
    let mut q = Queue::default();
    q.add(output_write(Output::Headphones));
    q.add(w(Setting::Eq, Val::On(true)));
    q.add(output_write(Output::Speakers));
    assert_eq!(
        settings(&q),
        [Setting::Output, Setting::Eq, Setting::Output]
    );
    // a write before a switch is not replaced by one after it
    let mut q = Queue::default();
    q.add(w(Setting::Eq, Val::On(true)));
    q.add(output_write(Output::Headphones));
    q.add(w(Setting::Eq, Val::On(false)));
    assert_eq!(settings(&q), [Setting::Eq, Setting::Output, Setting::Eq]);
    assert_eq!(q.writes[0].val, Val::On(true));
    // after the last switch writes still merge, and back-to-back switches are one
    q.add(w(Setting::Eq, Val::On(true)));
    assert_eq!(settings(&q), [Setting::Eq, Setting::Output, Setting::Eq]);
    let mut q = Queue::default();
    q.add(output_write(Output::Headphones));
    q.add(output_write(Output::Speakers));
    assert_eq!(settings(&q), [Setting::Output]);
    assert_eq!(
        q.writes[0].target,
        Target::Hid(Action::SetOutput(Output::Speakers))
    );
}

#[test]
fn a_turn_is_split_after_each_output_switch() {
    let mut q = Queue::default();
    q.add(output_write(Output::Headphones));
    q.add(w(Setting::Eq, Val::On(true)));
    q.add(output_write(Output::Speakers));
    q.add(w(Setting::Sbx, Val::On(true)));
    q.add(Cmd::Read { user: true });
    let parts = q.split();
    let got: Vec<Vec<Setting>> = parts.iter().map(settings).collect();
    assert_eq!(
        got,
        [
            vec![Setting::Output],
            vec![Setting::Eq],
            vec![Setting::Output],
            vec![Setting::Sbx]
        ]
    );
    assert!(parts[3].read && parts[3].user);
    assert!(parts[..3].iter().all(|p| !p.user && !p.read));
    // a turn ending on a switch has no empty part after it
    let mut q = Queue::default();
    q.add(w(Setting::Eq, Val::On(true)));
    q.add(output_write(Output::Speakers));
    assert_eq!(q.split().len(), 2);
}

/// A G6 that keeps the output and the EQ it is sent, and records the EQ each switch left behind (the per-output
/// memory's view).
struct Outputs {
    output: Output,
    eq: bool,
    kept: Vec<(Output, bool)>,
}

impl Device for Outputs {
    fn send(&mut self, w: &Write, _r: &[HidReport]) -> Result<(), String> {
        match &w.target {
            Target::Hid(Action::SetOutput(o)) => self.output = *o,
            Target::Hid(_) => self.eq = w.val == Val::On(true),
            Target::Os(_) => {}
        }
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        let mut s = sample::live_status();
        s.output = Some(self.output.name().into());
        Ok(s)
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
    fn output_memory(&mut self, _before: &DeviceStatus, _target: Output) -> Option<OutputSettings> {
        self.kept.push((self.output, self.eq));
        None
    }
}

#[test]
fn an_eq_edit_between_two_switches_is_kept_for_the_output_it_was_made_on() {
    let mut dev = Outputs {
        output: Output::Speakers,
        eq: false,
        kept: Vec::new(),
    };
    let mut q = Queue::default();
    q.add(output_write(Output::Headphones));
    q.add(w(Setting::Eq, Val::On(true)));
    q.add(output_write(Output::Speakers));
    let results: Vec<ReadResult> = q.split().iter().map(|p| serve(&mut dev, p)).collect();
    assert_eq!(results.len(), 3);
    // the second switch left Headphones with the EQ on, not Speakers
    assert_eq!(
        dev.kept,
        [(Output::Speakers, false), (Output::Headphones, true)]
    );
    assert_eq!(dev.output, Output::Speakers);
}

/// A G6 that answers nothing for its first reads after a write, as one settling after an output switch can.
struct Silent {
    failing: usize,
    reads: usize,
}

impl Device for Silent {
    fn send(&mut self, _w: &Write, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        self.reads += 1;
        if self.reads <= self.failing {
            status_of(DeviceStatus::default())
        } else {
            Ok(sample::live_status())
        }
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
}

#[test]
fn a_read_back_that_failed_after_a_write_is_read_again() {
    let mut dev = Silent {
        failing: 2,
        reads: 0,
    };
    let r = serve(&mut dev, &switch_to_headphones());
    assert_eq!(dev.reads, 3);
    assert!(r.status.is_ok());
    // a read alone is not retried
    let mut dev = Silent {
        failing: 1,
        reads: 0,
    };
    let mut q = Queue::default();
    q.add(Cmd::Read { user: false });
    assert!(serve(&mut dev, &q).status.is_err());
    assert_eq!(dev.reads, 1);
}

/// A G6 that stays listed while its reads fail at first, and whose lighting frames fail.
struct Listed {
    failing: bool,
}

impl Device for Listed {
    fn send(&mut self, _w: &Write, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        if std::mem::take(&mut self.failing) {
            Err("no answer".into())
        } else {
            Ok(sample::live_status())
        }
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Err("gone".into())
    }
    fn end_frames(&mut self) {}
    fn present(&mut self) -> Option<bool> {
        Some(true)
    }
}

#[test]
fn a_listed_g6_whose_read_failed_is_read_again() {
    let at = Instant::now();
    let mut dev = Listed { failing: false };
    let mut known = Known::default();
    let mut watch = PresenceWatch::new(at);
    let first = read_quietly(&mut dev, &mut known);
    assert!(first.status.is_ok());
    watch.deliver_at(at, first, false, &mut |_| {});
    // the effect's frame fails and so does the read with it: the presence state must see that read
    dev.failing = true;
    let mut running = Some(Effector::new(cycle(), at));
    let mut ended = None;
    stop_without_restore(
        &mut dev,
        &mut running,
        &mut |r| ended = Some(r),
        &mut known,
        "frame failed".into(),
    );
    let ended = ended.unwrap();
    assert!(ended.effect_ended.is_some());
    assert!(ended.status.is_err());
    watch.deliver_at(at, ended, false, &mut |_| {});
    // still listed, so a recovery read follows without being asked
    let next = watch.due(false).unwrap();
    assert!(watch.poll(&mut dev, &mut known, false, || next, &mut |_| {}));
    let read = read_quietly(&mut dev, &mut known);
    assert!(read.status.is_ok());
    watch.deliver_at(next, read, false, &mut |_| {});
    let next = watch.due(false).unwrap();
    assert!(!watch.poll(&mut dev, &mut known, false, || next, &mut |_| {}));
}

/// A G6 that answers nothing (or isn't found), and the window starts closing once `close_after` writes went out.
struct Closing {
    sent: Vec<Setting>,
    reads: usize,
    close_after: usize,
    no_device: bool,
}

impl Device for Closing {
    fn send(&mut self, w: &Write, _r: &[HidReport]) -> Result<(), String> {
        self.sent.push(w.setting);
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        self.reads += 1;
        if self.no_device {
            Err(NO_DEVICE.into())
        } else {
            Err(NO_ANSWER.into())
        }
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
    fn leaving(&self) -> bool {
        self.sent.len() >= self.close_after
    }
}

#[test]
fn a_closing_window_stops_the_turn_short() {
    let mut dev = Closing {
        sent: Vec::new(),
        reads: 0,
        close_after: 1,
        no_device: false,
    };
    let mut q = Queue::default();
    q.add(w(Setting::Eq, Val::On(true)));
    q.add(w(Setting::Sbx, Val::On(true)));
    q.add(output_write(Output::Headphones));
    q.add(w(Setting::Eq, Val::On(false)));
    let mut got = Vec::new();
    serve_parts(&mut dev, q, &mut |r| got.push(r));
    // the first write went, the second is refused unsent, the read is not retried and no later part is served
    assert_eq!(dev.sent, [Setting::Eq]);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].writes[1].result, Err(NOT_SENT_LEAVING.into()));
    assert_eq!(dev.reads, 1);
}

#[test]
fn a_read_back_that_found_no_g6_is_not_read_again() {
    let mut dev = Closing {
        sent: Vec::new(),
        reads: 0,
        close_after: usize::MAX,
        no_device: true,
    };
    let mut q = Queue::default();
    q.add(w(Setting::Eq, Val::On(true)));
    assert!(serve(&mut dev, &q).status.is_err());
    assert_eq!(dev.reads, 1);
    // one where the G6 said nothing is
    dev.no_device = false;
    dev.reads = 0;
    let _ = serve(&mut dev, &q);
    assert_eq!(dev.reads, 1 + SETTLE_TRIES);
}

/// A G6 that takes the switches it is sent, but whose read-back keeps showing the old output for `lag` reads after
/// each one; it records what was sent and every commit of the per-output memory.
struct Lagging {
    shown: Output,
    target: Output,
    lag: usize,
    since: usize,
    sent: Vec<Setting>,
    commits: Vec<&'static str>,
    /// The window starts closing at this read.
    close_at: Option<usize>,
    reads: usize,
    /// The switch's send fails (its report may have gone out all the same).
    fail_switch: bool,
    /// After the first read, every read finds the G6 silent.
    silent_after: bool,
    saved_eq: bool,
    restore_reads: Vec<usize>,
    clock: Instant,
}

impl Device for Lagging {
    fn send(&mut self, w: &Write, r: &[HidReport]) -> Result<(), String> {
        if let Target::Hid(Action::SetOutput(o)) = &w.target {
            if r != g6_proto::commands::select_output(*o) {
                assert_eq!(self.shown, *o);
                self.restore_reads.push(self.since);
                return Ok(());
            }
            if self.fail_switch {
                return Err("the write failed".into());
            }
            self.target = *o;
            self.since = 0;
        }
        self.sent.push(w.setting);
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        self.reads += 1;
        self.since += 1;
        if self.silent_after && self.reads > 1 {
            return Err(NO_ANSWER.into());
        }
        if self.since > self.lag {
            self.shown = self.target;
        }
        let mut s = sample::live_status();
        s.output = Some(self.shown.name().into());
        Ok(s)
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
    fn output_memory(&mut self, _: &DeviceStatus, _: Output) -> Option<OutputSettings> {
        self.saved_eq.then_some(OutputSettings {
            eq: Some(true),
            ..Default::default()
        })
    }
    fn output_clock(&self) -> Instant {
        self.clock
    }
    fn output_now(&mut self) -> Option<Output> {
        (self.saved_eq && self.shown == self.target).then_some(self.shown)
    }
    fn output_pause(&mut self, delay: Duration) {
        self.clock += delay;
    }
    fn switch_sent(&mut self, sent: bool) {
        self.commits.push(if sent { "sent" } else { "dropped" });
    }
    fn switch_unsure(&mut self) {
        self.commits.push("unsure");
    }
    fn leaving(&self) -> bool {
        self.close_at.is_some_and(|c| self.reads >= c)
    }
}

fn lagging(lag: usize) -> Lagging {
    Lagging {
        shown: Output::Speakers,
        target: Output::Speakers,
        lag,
        since: 0,
        sent: Vec::new(),
        commits: Vec::new(),
        close_at: None,
        reads: 0,
        fail_switch: false,
        silent_after: false,
        saved_eq: false,
        restore_reads: Vec::new(),
        clock: Instant::now(),
    }
}

#[test]
fn saved_eq_waits_for_a_late_read_and_is_never_sent_for_a_refused_switch() {
    for lag in [2, usize::MAX] {
        let mut dev = lagging(lag);
        dev.saved_eq = true;
        let mut q = Queue::default();
        q.add(output_write(Output::Headphones));
        let r = serve(&mut dev, &q);
        assert_eq!(dev.sent, [Setting::Output]);
        if lag == 2 {
            assert_eq!(dev.restore_reads, [3]);
            assert_eq!(dev.since, 4, "read back after the restore");
            assert_eq!(r.accepted_output, Some(Output::Headphones));
        } else {
            assert!(dev.restore_reads.is_empty());
            assert_eq!(dev.commits, ["unsure"]);
        }
    }
}

fn switch_then_eq() -> Queue {
    let mut q = Queue::default();
    q.add(output_write(Output::Headphones));
    q.add(w(Setting::Eq, Val::On(true)));
    q.add(Cmd::Read { user: true });
    q
}

#[test]
fn a_switch_the_read_back_contradicts_blocks_the_later_parts() {
    let mut dev = lagging(usize::MAX);
    let mut got = Vec::new();
    serve_parts(&mut dev, switch_then_eq(), &mut |r| got.push(r));
    assert_eq!(got.len(), 2);
    // the switch went out, but the EQ meant for Headphones was not sent and the memory was not committed
    assert_eq!(dev.sent, [Setting::Output]);
    // the memory is kept, but with no last target
    assert_eq!(dev.commits, ["unsure"]);
    assert_eq!(
        got[1].writes[0].result,
        Err(format!("{NOT_SENT_STILL}Speakers"))
    );
}

#[test]
fn a_switch_the_read_back_shows_late_lets_the_later_parts_go() {
    // the first read and one re-read still show Speakers, then Headphones
    let mut dev = lagging(2);
    let mut got = Vec::new();
    serve_parts(&mut dev, switch_then_eq(), &mut |r| got.push(r));
    assert_eq!(dev.sent, [Setting::Output, Setting::Eq]);
    assert_eq!(dev.commits, ["sent"]);
    assert!(got[1].writes[0].result.is_ok());
    assert_eq!(
        got[0].status.as_ref().unwrap().output.as_deref(),
        Some("Headphones")
    );
}

#[test]
fn a_window_closing_during_the_re_reads_leaves_the_switch_unsure() {
    let mut dev = lagging(usize::MAX);
    // one read before the switch, one read-back: then the window closes
    dev.close_at = Some(2);
    let mut got = Vec::new();
    serve_parts(&mut dev, switch_then_eq(), &mut |r| got.push(r));
    assert_eq!(dev.commits, ["unsure"]);
    assert_eq!(dev.reads, 2);
    assert_eq!(dev.sent, [Setting::Output]);
    assert_eq!(got.len(), 1);
}

#[test]
fn a_switch_whose_send_failed_keeps_its_memory_unsure() {
    let mut dev = lagging(0);
    dev.fail_switch = true;
    let mut attempted = Vec::new();
    serve_parts(&mut dev, switch_then_eq(), &mut |r| {
        attempted.extend(r.switch_attempted);
    });
    assert_eq!(attempted, [Output::Headphones]);
    assert_eq!(dev.commits, ["unsure"]);
}

#[test]
fn a_switch_no_read_back_shows_is_not_committed_as_made() {
    // the read before the switch answers; every read-back after it finds the G6 silent
    let mut dev = lagging(0);
    dev.silent_after = true;
    serve_parts(&mut dev, switch_then_eq(), &mut |_| {});
    assert_eq!(dev.commits, ["unsure"]);
}

#[test]
fn a_write_for_the_output_a_switch_failed_to_reach_is_refused_in_the_next_turn() {
    let mut dev = lagging(usize::MAX);
    let mut known = Known::default();
    let mut q = Queue::default();
    q.add(output_write(Output::Headphones));
    serve_parts_seen(&mut dev, q, &mut known, &mut |_| {});
    assert_eq!(known.seen, Some(Output::Speakers));
    let mut q = Queue::default();
    q.add(Cmd::Write(Write {
        setting: Setting::Eq,
        val: Val::On(true),
        target: Target::Hid(Action::Eq(true)),
        on: Some(Output::Headphones),
    }));
    let mut got = Vec::new();
    serve_parts_seen(&mut dev, q, &mut known, &mut |r| got.push(r));
    assert_eq!(dev.sent, [Setting::Output]);
    assert_eq!(
        got[0].writes[0].result,
        Err(format!("{NOT_SENT_REPORTS}Speakers"))
    );
}

/// A turn that sent a Direct mode change doesn't heal from its read-back: the clock followed the write already, and a
/// read still showing the old Direct mode would turn it back. Any other turn heals from its read.
#[test]
fn the_turn_of_a_direct_mode_change_does_not_heal() {
    let mut dev = Clocked {
        sent: Vec::new(),
        follows: Vec::new(),
        fail: None,
        checks: (Some(1), None),
        reads: Vec::new(),
        asked: 0,
        heals: Vec::new(),
    };
    serve(
        &mut dev,
        &direct_write(Setting::DirectMode, Action::DirectMode(true), true),
    );
    assert_eq!(dev.follows, [true]);
    assert!(dev.heals.is_empty(), "{:?}", dev.heals);
    serve(&mut dev, &direct_write(Setting::Eq, Action::Eq(true), true));
    // the live sample has Direct mode on
    assert_eq!(dev.heals, [Some(true)]);
}

/// Fail closed: a Direct mode change the G6 doesn't confirm leaves the clock alone and asks for a read of its own;
/// that read (a turn without the write) heals the clock once Direct mode reads back.
#[test]
fn an_unconfirmed_direct_mode_leaves_the_clock_and_the_next_read_heals() {
    let mut dev = Clocked {
        sent: Vec::new(),
        follows: Vec::new(),
        fail: None,
        checks: (Some(1), None),
        reads: vec![None; g6_osaudio::clock::POLL_TRIES],
        asked: 0,
        heals: Vec::new(),
    };
    let r = serve(
        &mut dev,
        &direct_write(Setting::DirectMode, Action::DirectMode(true), true),
    );
    assert!(dev.follows.is_empty(), "the clock was left alone");
    assert!(r.writes[0].recheck);
    let e = r.writes[0].follow_up.clone().unwrap();
    assert!(e.contains("could not be confirmed"), "{e}");
    assert!(dev.heals.is_empty(), "no heal in the write's own turn");
    // the read of its own: the live sample reads Direct mode on, so the heal gets it
    let mut q = Queue::default();
    q.add(Cmd::Read { user: false });
    serve(&mut dev, &q);
    assert_eq!(dev.heals, [Some(true)]);
    // an unknown G6 count refuses too, without a recheck
    let mut dev = Clocked {
        sent: Vec::new(),
        follows: Vec::new(),
        fail: None,
        checks: (None, Some(true)),
        reads: Vec::new(),
        asked: 0,
        heals: Vec::new(),
    };
    let r = serve(
        &mut dev,
        &direct_write(Setting::DirectMode, Action::DirectMode(true), true),
    );
    assert!(dev.follows.is_empty());
    assert!(!r.writes[0].recheck);
    assert!(
        r.writes[0]
            .follow_up
            .clone()
            .unwrap()
            .contains("could not be counted")
    );
}

/// `stop` says whether the thread is done: it tells another copy that the G6 is free. Not when it is still at work after
/// the wait, however often it is asked, and yes when it ended, also by a panic (its end of the channel is gone).
#[test]
fn stopping_says_whether_the_thread_is_done() {
    let worker = |done| Worker {
        tx: None,
        done: Some(done),
        leaving: Arc::default(),
        mute_switches: Arc::default(),
        notifications: Arc::default(),
        owed: Arc::default(),
        ended: true,
    };
    let (at_work, done) = mpsc::channel::<()>();
    let mut w = worker(done);
    assert!(!w.stop(), "still at work");
    assert!(!w.stop(), "and nothing is known of it since");
    drop(at_work);
    let (ended, done) = mpsc::channel::<()>();
    ended.send(()).expect("told");
    let mut w = worker(done);
    assert!(w.stop() && w.stop());
    let (panicked, done) = mpsc::channel::<()>();
    drop(panicked);
    assert!(worker(done).stop());
}

/// Closing waits past its usual time only while playback is still muted for a switch, and not for ever.
#[test]
fn closing_waits_longer_for_an_unmute_only() {
    let ms = Duration::from_millis;
    let (done_tx, done) = mpsc::channel::<()>();
    let owed = Arc::new(AtomicBool::new(false));
    // nothing is owed: the usual time, though the thread never says it is done
    let t = Instant::now();
    assert!(!wait_left(&done, &owed, ms(30), LONG * 6));
    assert!(t.elapsed() < LONG * 3);
    // owed: past the usual time, until it is done
    owed.store(true, Ordering::SeqCst);
    let made = Arc::new(AtomicBool::new(false));
    let made2 = Arc::clone(&made);
    let thread = thread::spawn(move || {
        thread::sleep(ms(100));
        made2.store(true, Ordering::SeqCst);
        done_tx.send(()).unwrap();
        done_tx
    });
    assert!(wait_left(&done, &owed, ms(1), LONG * 6));
    assert!(made.load(Ordering::SeqCst), "the unmute was waited for");
    let _open = thread.join().unwrap();
    // owed and never made
    owed.store(true, Ordering::SeqCst);
    let t = Instant::now();
    assert!(!wait_left(&done, &owed, ms(1), ms(50)));
    assert!(t.elapsed() >= ms(50) && t.elapsed() < LONG * 3);
}

/// A panic on the window's thread drops the worker without a `stop`.
#[test]
fn a_dropped_worker_is_waited_for() {
    let (tx, rx) = mpsc::channel::<Cmd>();
    let (done_tx, done) = mpsc::channel::<()>();
    let left = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&left);
    thread::spawn(move || {
        while rx.recv().is_ok() {}
        thread::sleep(Duration::from_millis(10));
        flag.store(true, Ordering::SeqCst);
        let _ = done_tx.send(());
    });
    let w = Worker {
        tx: Some(tx),
        done: Some(done),
        leaving: Arc::default(),
        mute_switches: Arc::default(),
        notifications: Arc::default(),
        owed: Arc::new(AtomicBool::new(true)),
        ended: true,
    };
    let leaving = Arc::clone(&w.leaving);
    drop(w);
    assert!(left.load(Ordering::SeqCst));
    assert!(leaving.load(Ordering::SeqCst));
}

/// The read before a switch finds the G6 silent: the output memory hears of the switch all the same, with no output, so
/// it drops what is stale.
#[test]
fn a_switch_after_a_failed_read_is_told_to_the_memory() {
    let mut dev = Remembers {
        sent: Vec::new(),
        asked: None,
        wrong_reads: 0,
        failed_reads: 1,
    };
    let mut q = Queue::default();
    q.add(output_write(Output::Headphones));
    serve(&mut dev, &q);
    assert_eq!(dev.asked, Some((None, Output::Headphones)));
}
