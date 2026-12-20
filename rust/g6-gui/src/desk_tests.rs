//! Tests of `desk`.

use super::*;
use crate::intent::OsWrite;
use crate::sample::Sample;
use crate::worker::{Device, Queue, serve, serve_parts, serve_parts_seen};
use std::collections::HashSet;

use g6_proto::wire::HidReport;

/// A G6 that records every report, applies what it was asked (unless told not to) and can refuse or vanish.
struct Fake {
    status: DeviceStatus,
    /// Windows' view of the mixer, updated by an OS write unless `stubborn`.
    mixer: Option<crate::model::MixerView>,
    sent: Vec<HidReport>,
    writes: Vec<(Setting, Val)>,
    os_writes: Vec<OsWrite>,
    refuse: bool,
    stubborn: bool,
    gone: bool,
    /// Reads fail (the HID interface is gone) while Windows' mixer still takes writes.
    read_gone: bool,
    /// The next reads fail outright, as they can while the G6 settles after a switch.
    failed_reads: usize,
    /// The next reads leave the output out, as the G6 does while it settles after a switch.
    silent_output: usize,
    /// The next reads answer the other output, as a G6 settling after a write might.
    wrong_output: usize,
    /// The next reads leave the EQ switch out, as a G6 still settling can.
    silent_eq: usize,
    /// The per-output memory: an output switch keeps the EQ of the output it leaves and puts back the one kept for
    /// the output it enters, as the real switch does through `output_memory`. Off unless a test turns it on.
    memory: Option<std::collections::HashMap<String, Val>>,
    /// Linux's clock source does not follow a Direct mode change: why.
    clock_fail: Option<g6_osaudio::clock::ClockError>,
    /// A mixer write lands on the system's nearest step: the value it reads back as instead.
    quantize: Option<Val>,
    /// The G6 ties SBX and the EQ, as the real one does (`doc/protocol.md`, "SBX and the EQ"): the EQ on turns SBX
    /// on, SBX off turns the EQ off.
    linked: bool,
    /// How many status reads were made.
    reads: usize,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            status: Sample::Busy.model().status,
            mixer: Some(crate::sample::busy_mixer()),
            sent: Vec::new(),
            writes: Vec::new(),
            os_writes: Vec::new(),
            refuse: false,
            stubborn: false,
            gone: false,
            read_gone: false,
            failed_reads: 0,
            silent_output: 0,
            wrong_output: 0,
            silent_eq: 0,
            memory: None,
            clock_fail: None,
            quantize: None,
            linked: false,
            reads: 0,
        }
    }

    fn fail(&self) -> Option<String> {
        if self.gone {
            Some("No G6 could be found.".into())
        } else if self.refuse {
            Some("the write failed".into())
        } else {
            None
        }
    }
}

impl Device for Fake {
    fn hid_g6_count(&mut self) -> Option<usize> {
        Some(1)
    }
    fn direct_mode_now(&mut self) -> Option<bool> {
        self.status.direct_mode
    }
    fn output_now(&mut self) -> Option<Output> {
        let silent = self.gone || self.read_gone || self.silent_output > 0;
        crate::facts::output_of(&self.status).filter(|_| !silent)
    }
    fn follow_clock(&mut self, _direct: bool) -> Result<(), g6_osaudio::clock::ClockError> {
        self.clock_fail.clone().map_or(Ok(()), Err)
    }
    fn send(&mut self, w: &Write, reports: &[HidReport]) -> Result<(), String> {
        if let Some(e) = self.fail() {
            return Err(e);
        }
        self.sent.extend_from_slice(reports);
        self.writes.push((w.setting, w.val));
        if !self.stubborn {
            let mut m = Model::with_status(self.status.clone(), self.mixer.clone());
            if w.setting == Setting::Output
                && let Some(mem) = self.memory.as_mut()
            {
                let leaving = m.status.output.clone().unwrap_or_default();
                if let Some(eq) = Setting::Eq.current(&m) {
                    mem.insert(leaving, eq);
                }
                w.setting.put(w.val, &mut m);
                let entering = m.status.output.clone().unwrap_or_default();
                if let Some(eq) = mem.get(&entering).copied() {
                    Setting::Eq.put(eq, &mut m);
                }
                self.status = m.status;
                return Ok(());
            }
            w.setting.put(w.val, &mut m);
            if self.linked {
                match (w.setting, w.val) {
                    (Setting::Eq, Val::On(true)) => Setting::Sbx.put(Val::On(true), &mut m),
                    (Setting::Sbx, Val::On(false)) => Setting::Eq.put(Val::On(false), &mut m),
                    _ => {}
                }
            }
            self.status = m.status;
        }
        Ok(())
    }
    fn os_write(&mut self, w: &Write, os: &OsWrite) -> Result<(), String> {
        if let Some(e) = self.fail() {
            return Err(e);
        }
        self.os_writes.push(os.clone());
        self.writes.push((w.setting, w.val));
        if !self.stubborn {
            let mut m = Model::with_status(self.status.clone(), self.mixer.clone());
            w.setting.put(self.quantize.unwrap_or(w.val), &mut m);
            self.mixer = m.mixer;
        }
        Ok(())
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
    fn read(&mut self) -> Result<DeviceStatus, String> {
        self.reads += 1;
        if self.failed_reads > 0 {
            self.failed_reads -= 1;
            Err("The G6 was found but did not answer.".into())
        } else if self.gone || self.read_gone {
            Err("No G6 could be found.".into())
        } else {
            let mut s = self.status.clone();
            if self.silent_output > 0 {
                self.silent_output = self.silent_output.saturating_sub(1);
                s.output = None;
            }
            if self.silent_eq > 0 {
                self.silent_eq -= 1;
                s.eq_enabled = None;
            }
            if self.wrong_output > 0 {
                self.wrong_output -= 1;
                s.output = Some(
                    if s.output.as_deref() == Some("Speakers") {
                        "Headphones"
                    } else {
                        "Speakers"
                    }
                    .into(),
                );
            }
            Ok(s)
        }
    }
    fn mixer(&mut self) -> Option<crate::model::MixerView> {
        self.mixer.clone()
    }
}

/// The window and its worker, without either: a model, the desk and the fake.
struct Rig {
    m: Model,
    desk: Desk,
    dev: Fake,
    t: Instant,
    toast: Option<String>,
    /// What the worker knows, carried between turns.
    known: crate::watch::Known,
}

impl Rig {
    fn new() -> Rig {
        let dev = Fake::new();
        Rig {
            m: Model::with_status(dev.status.clone(), dev.mixer.clone()),
            desk: Desk::default(),
            dev,
            t: Instant::now(),
            toast: None,
            known: Default::default(),
        }
    }

    /// The worker's turn for these commands.
    fn run(&mut self, cmds: Vec<Cmd>) {
        if cmds.is_empty() {
            return;
        }
        let mut q = Queue::default();
        for c in cmds {
            q.add(c);
        }
        // Part by part, as the worker serves a turn; the last toast made is the one left showing.
        let mut results = Vec::new();
        serve_parts_seen(&mut self.dev, q, &mut self.known, &mut |r| results.push(r));
        self.toast = None;
        for r in results {
            if let Some(t) = self.desk.reconcile(&mut self.m, r, self.t) {
                self.toast = Some(t.text);
            }
        }
    }

    fn act(&mut self, s: Setting, v: Val, phase: Phase) -> Option<Cmd> {
        match self.desk.intent(&self.m, s, v, phase, self.t) {
            Ok(c) => c,
            Err(t) => {
                self.toast = Some(t.text);
                None
            }
        }
    }

    fn click(&mut self, s: Setting, v: Val) {
        let c = self.act(s, v, Phase::Click);
        self.run(c.into_iter().collect());
    }

    fn later(&mut self, ms: u64) {
        self.t += Duration::from_millis(ms);
    }

    /// The window's `about_to_wait`: a follow-up read whose time has come goes now. True when one went.
    fn follow(&mut self) -> bool {
        let Some(cmd) = self.desk.follow_up(self.t) else {
            return false;
        };
        self.run(vec![cmd]);
        true
    }
}

fn hex(r: &HidReport) -> String {
    g6_proto::wire::hex(r).trim_end_matches('0').to_string()
}

/// The HID reports `tests/vectors/writes.json` keeps for this `g6` command line.
fn cli_reports(argv: &[&str]) -> Vec<String> {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/vectors/writes.json"),
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let c = v["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| {
            c["argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap())
                .eq(argv.iter().copied())
        })
        .unwrap_or_else(|| panic!("no case for {argv:?}"));
    c["hid"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h.as_str().unwrap().trim_end_matches('0').to_string())
        .collect()
}

#[test]
fn a_read_that_leaves_values_out_is_read_again_quietly() {
    let t0 = Instant::now();
    let mut m = Sample::Busy.model();
    let mut desk = Desk::default();
    let read = |status: DeviceStatus| ReadResult {
        user: false,
        status: Ok(status),
        mixer: None,
        mixer_why: None,
        notice: None,
        writes: Vec::new(),
        effect_ended: None,
        more: false,
        mute_notice: None,
        outside: None,
        outside_mdmix: false,
        accepted_output: None,
        switch_attempted: None,
        presence: None,
    };
    let full = m.status.clone();
    let partial = DeviceStatus {
        decoder_mode: None,
        ..full.clone()
    };
    assert_eq!(desk.reconcile(&mut m, read(partial.clone()), t0), None);
    assert!(m.stale && m.status.decoder_mode.is_some());
    let due = desk.settle_due().unwrap();
    assert!(desk.follow_up(t0).is_none());
    assert!(matches!(
        desk.follow_up(due),
        Some(Cmd::Read { user: false })
    ));
    // Still left out: a few more tries, further apart, then no more.
    let mut at = due;
    for _ in 1..REFRESH_TRIES {
        desk.reconcile(&mut m, read(partial.clone()), at);
        at = desk.settle_due().unwrap();
        assert!(desk.follow_up(at).is_some());
    }
    desk.reconcile(&mut m, read(partial), at);
    assert_eq!(desk.settle_due(), None);
    // A full answer ends it.
    desk.reconcile(&mut m, read(full), at);
    assert!(!m.stale && desk.settle_due().is_none());
}

/// Item 4: while an effect streams, neither the refresh nor the settle follow-ups ask for a read, and the window's
/// timer has nothing to wake for. When it stops, one quiet read goes, once; a read the user asked for, and a write's
/// own read-back, are not follow-ups and are not held.
#[test]
fn follow_up_reads_wait_for_an_effect_and_one_goes_when_it_stops() {
    let t0 = Instant::now();
    let mut m = Sample::Busy.model();
    let mut desk = Desk::default();
    let full = m.status.clone();
    let partial = DeviceStatus {
        decoder_mode: None,
        ..full.clone()
    };
    let read = |status: DeviceStatus| ReadResult {
        user: false,
        status: Ok(status),
        mixer: None,
        mixer_why: None,
        notice: None,
        writes: Vec::new(),
        effect_ended: None,
        more: false,
        mute_notice: None,
        outside: None,
        outside_mdmix: false,
        accepted_output: None,
        switch_attempted: None,
        presence: None,
    };
    // The effect runs, then a read leaves a value out: a refresh is scheduled but never asked for.
    assert_eq!(desk.hold_reads(true), None);
    desk.reconcile(&mut m, read(partial), t0);
    assert!(m.stale);
    assert_eq!(desk.settle_due(), None);
    let late = t0 + Duration::from_secs(600);
    assert_eq!(desk.follow_up(late), None);
    assert_eq!(desk.hold_reads(true), None);
    // It stops: exactly one quiet read, and none after.
    assert_eq!(desk.hold_reads(false), Some(Cmd::Read { user: false }));
    assert_eq!(desk.hold_reads(false), None);
    assert_eq!(desk.follow_up(late), None);
    assert_eq!(desk.settle_due(), None);
    // Nothing was waiting: stopping asks for nothing.
    let mut idle = Desk::default();
    assert_eq!(idle.hold_reads(true), None);
    assert_eq!(idle.hold_reads(false), None);
    // The read that answers in full ends the refreshing, as without an effect.
    desk.reconcile(&mut m, read(full), late);
    assert!(!m.stale && desk.settle_due().is_none());
}

/// A write sent during an effect is not held: its read-back goes with it, an unanswered value is read again at
/// 1 s, 3 s and 7 s, and the desk gives up at 8 s with its one toast, effect or not. Only the quiet refresh waits.
#[test]
fn a_write_during_an_effect_still_settles_and_times_out() {
    let mut rig = Rig::new();
    rig.desk.hold_reads(true);
    rig.dev.silent_output = usize::MAX;
    let c = rig
        .act(Setting::Output, Val::Int(0), Phase::Click)
        .expect("a write");
    rig.run(vec![c]);
    assert_eq!(rig.dev.writes, [(Setting::Output, Val::Int(0))]);
    assert!(rig.desk.pending.contains_key(&Setting::Output));
    assert_eq!(rig.desk.settle_due(), Some(rig.t + Duration::from_secs(1)));
    let start = rig.t;
    for (gap, due) in [(1000, 3), (2000, 7), (4000, 8)] {
        rig.later(gap);
        assert!(rig.follow(), "a settle read is due while the effect runs");
        assert_eq!(rig.toast, None);
        assert_eq!(
            rig.desk.settle_due(),
            Some(start + Duration::from_secs(due))
        );
    }
    rig.later(1000);
    let t = rig
        .desk
        .timed_out(&mut rig.m, rig.t)
        .expect("the give-up goes");
    assert_eq!(t.text, "Output: the G6 hasn't confirmed the change yet.");
    assert!(rig.desk.pending.is_empty());
}

#[test]
fn a_click_sends_exactly_the_cli_reports() {
    let mut rig = Rig::new();
    rig.click(Setting::DirectMode, Val::On(true));
    rig.click(Setting::EffectLevel(0), Val::Int(42));
    rig.click(Setting::MicBoost, Val::Int(30));
    let got: Vec<String> = rig.dev.sent.iter().map(hex).collect();
    // From tests/vectors/writes.json: --playback-direct-mode Enabled, --sbx-surround-value 42,
    // --recording-mic-boost-db 20.
    let mut want = cli_reports(&["--playback-direct-mode", "Enabled"]);
    want.extend(cli_reports(&["--sbx-surround-value", "42"]));
    want.extend(cli_reports(&["--recording-mic-boost-db", "30"]));
    assert_eq!(got, want);
    assert!(rig.desk.pending.is_empty());
    assert_eq!(rig.m.status.mic_boost_db, Some(30));
    assert_eq!(
        rig.toast.as_deref(),
        Some("Mic boost set to 30 dB. Ctrl+Z undoes it.")
    );
}

#[test]
fn the_switch_the_g6_changes_with_sbx_or_the_eq_shows_with_the_write_s_own_read_back() {
    let mut rig = Rig::new();
    rig.dev.linked = true;
    rig.dev.status.sbx_enabled = Some(true);
    rig.dev.status.eq_enabled = Some(true);
    rig.m = Model::with_status(rig.dev.status.clone(), rig.dev.mixer.clone());
    // SBX off: the G6 turns the EQ off, and the turn's read-back shows it with no read of its own.
    rig.click(Setting::Sbx, Val::On(false));
    assert_eq!(rig.dev.reads, 1);
    assert_eq!(rig.dev.writes, [(Setting::Sbx, Val::On(false))]);
    assert_eq!(rig.m.status.sbx_enabled, Some(false));
    assert_eq!(rig.m.status.eq_enabled, Some(false));
    assert!(rig.desk.pending.is_empty());
    assert_eq!(rig.desk.follow_up(rig.t + Duration::from_secs(10)), None);
    let shown = rig.desk.shown(&rig.m);
    assert_eq!(shown.status.eq_enabled, Some(false));
    // EQ on: the G6 turns SBX on, shown the same way.
    rig.click(Setting::Eq, Val::On(true));
    assert_eq!(rig.dev.reads, 2);
    assert_eq!(rig.m.status.eq_enabled, Some(true));
    assert_eq!(rig.m.status.sbx_enabled, Some(true));
    assert!(rig.desk.pending.is_empty());
}

#[test]
fn the_pending_value_is_shown_until_the_read_back_clears_it() {
    let mut rig = Rig::new();
    let before = rig
        .m
        .status
        .sbx_control(g6_proto::model::SbxControl::Surround)
        .unwrap()
        .level;
    let c = rig.act(Setting::EffectLevel(0), Val::Int(62), Phase::Click);
    assert!(c.is_some());
    // Not read back yet: the model is the device's, the picture the pending value.
    assert_eq!(
        Setting::EffectLevel(0).current(&rig.m),
        before.map(Val::Int)
    );
    assert_eq!(
        Setting::EffectLevel(0).current(&rig.desk.shown(&rig.m)),
        Some(Val::Int(62))
    );
    rig.run(c.into_iter().collect());
    assert!(rig.desk.pending.is_empty());
    assert_eq!(Setting::EffectLevel(0).current(&rig.m), Some(Val::Int(62)));
    assert_eq!(
        rig.toast.as_deref(),
        Some("SBX Surround set to 62 %. Ctrl+Z undoes it.")
    );
}

#[test]
fn a_toast_says_which_setting_it_is_about_so_it_can_take_that_one_s_place() {
    let mut rig = Rig::new();
    let c = rig.act(Setting::MicBoost, Val::Int(30), Phase::Click);
    let mut q = Queue::default();
    q.add(c.expect("a write"));
    let r = serve(&mut rig.dev, &q);
    let t = rig
        .desk
        .reconcile(&mut rig.m, r, rig.t)
        .expect("a confirmation");
    assert_eq!(t.setting, Some(Setting::MicBoost));
    assert!(t.text.starts_with("Mic boost set to 30 dB."), "{}", t.text);
    // A read is about no setting: it stands on its own.
    let mut q = Queue::default();
    q.add(Cmd::Read { user: true });
    let r = serve(&mut rig.dev, &q);
    let t = rig
        .desk
        .reconcile(&mut rig.m, r, rig.t)
        .expect("a read's answer");
    assert_eq!(t.setting, None);
    assert_eq!(t.text, "Status read from the G6.");
}

#[test]
fn a_drag_is_throttled_and_the_release_sends_the_last_value() {
    let mut rig = Rig::new();
    let s = Setting::EffectLevel(1);
    let mut cmds = Vec::new();
    // 100 moves, 4 ms apart: 400 ms of dragging.
    for i in 0..100 {
        cmds.extend(rig.act(s, Val::Int(i), Phase::Drag));
        rig.later(4);
        cmds.extend(rig.desk.tick(&rig.m, rig.t));
    }
    let during = cmds.len();
    // At most one write per 80 ms (the first goes at once), and every one of them the latest value then.
    // The first move goes at once, the rest are throttled.
    assert!((2..=6).contains(&during), "{during} writes");
    cmds.extend(rig.act(s, Val::Int(99), Phase::Release));
    let last = cmds.last().cloned();
    assert!(
        matches!(
            last,
            Some(Cmd::Write(Write {
                val: Val::Int(99),
                ..
            }))
        ),
        "{last:?}"
    );
    assert!(rig.desk.dragging().is_none());
    rig.run(cmds);
    // The worker merged what waited: one write, the last value, and it is read back.
    assert_eq!(rig.dev.writes, [(s, Val::Int(99))]);
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.m), Some(Val::Int(99)));
}

/// Dragging a handle on the curve goes through the toolkit's slider over `handle_track` and the same desk as the
/// band's slider: one write at once, then at most one per 80 ms with the newest value, and the release sends the
/// last.
#[test]
fn a_handle_drag_coalesces_writes() {
    use crate::pages::{eq_plot, handle_column, handle_track, handle_y};
    use mdshared_ui::gfx::Rect;
    use mdshared_ui::slider::Slider;
    let mut rig = Rig::new();
    let s = Setting::EqBand(3);
    let pre = rig.m.status.eq_preamp_db.unwrap_or(0.0);
    let now = s.current(&rig.m).expect("a band read");
    let area = eq_plot(Rect::new(0.0, 0.0, 600.0, 150.0));
    let col = handle_column(area, 3);
    let track = handle_track(col, pre);
    let mut sl = Slider::new(-12.0, 12.0, s.unit_of(now))
        .step(0.5)
        .vertical();
    let from = handle_y(area, f64::from(s.unit_of(now)) + pre);
    assert!(sl.press(track, col.cx(), from));
    let mut cmds: Vec<Cmd> = rig
        .act(s, s.val_of(sl.value()), Phase::Drag)
        .into_iter()
        .collect();
    assert_eq!(
        cmds.len(),
        0,
        "the press, where the handle stands, writes nothing"
    );
    // 100 moves up the plot, 4 ms apart.
    for i in 1..=100 {
        let y = from - i as f32 * 0.5;
        if sl.drag(track, col.cx(), y) {
            cmds.extend(rig.act(s, s.val_of(sl.value()), Phase::Drag));
        }
        rig.later(4);
        cmds.extend(rig.desk.tick(&rig.m, rig.t));
    }
    let during = cmds.len();
    // The first move goes at once, the rest are throttled.
    assert!((2..=6).contains(&during), "{during} writes");
    sl.release();
    let last = s.val_of(sl.value());
    cmds.extend(rig.act(s, last, Phase::Release));
    rig.run(cmds);
    assert_eq!(rig.dev.writes.last(), Some(&(s, last)));
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.m), Some(last));
}

#[test]
fn a_press_and_release_without_a_move_sends_nothing_and_keeps_the_undo() {
    let mut rig = Rig::new();
    // An earlier change leaves something to undo.
    let a = Setting::EffectLevel(1);
    rig.click(a, Val::Int(33));
    let undo = rig.desk.undo;
    assert!(undo.is_some());
    let sent = rig.dev.sent.len();
    let s = Setting::EffectLevel(0);
    let v = s.current(&rig.m).expect("read");
    assert!(
        rig.act(s, v, Phase::Drag).is_none(),
        "the press writes nothing"
    );
    rig.later(200);
    assert!(rig.act(s, v, Phase::Release).is_none(), "nor the release");
    assert_eq!(rig.dev.sent.len(), sent);
    assert!(rig.desk.pending.is_empty() && rig.desk.dragging().is_none());
    assert_eq!(format!("{:?}", rig.desk.undo), format!("{undo:?}"));
}

#[test]
fn the_curve_has_a_handle_per_band_read() {
    let out = frame_of(&Sample::Busy.model(), Page::Equalizer);
    let n = (0..10u8)
        .filter(|i| out.hits.rect_of(Hit::Handle(Setting::EqBand(*i))).is_some())
        .count();
    assert_eq!(n, 10);
}

/// Keys end their gesture with a release of the value shown: the pending value is then read back, cleared, and
/// Undo has the value from before.
#[test]
fn a_key_gesture_ended_by_a_release_settles_and_can_be_undone() {
    let mut rig = Rig::new();
    let s = Setting::EffectLevel(1);
    let was = s.current(&rig.m);
    let c = rig.act(s, Val::Int(10), Phase::Drag);
    rig.run(c.into_iter().collect());
    // Held: the read-back doesn't settle it, as for a drag in progress.
    assert!(rig.desk.pending.contains_key(&s));
    let c = rig.act(s, Val::Int(10), Phase::Release);
    rig.run(c.into_iter().collect());
    assert!(rig.desk.dragging().is_none());
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.m), Some(Val::Int(10)));
    assert_eq!(
        rig.desk.undo.map(|u| (u.setting, Some(u.before))),
        Some((s, was))
    );
}

/// Two quick keys on one slider, then a key on the next: the first slider's newest value still goes, and settles.
#[test]
fn a_waiting_value_survives_the_focus_moving_to_another_slider() {
    let mut rig = Rig::new();
    let a = Setting::EffectLevel(1);
    let b = Setting::EffectLevel(2);
    let mut cmds = Vec::new();
    cmds.extend(rig.act(a, Val::Int(10), Phase::Drag));
    cmds.extend(rig.act(a, Val::Int(11), Phase::Drag));
    rig.later(20);
    cmds.extend(rig.act(b, Val::Int(10), Phase::Drag));
    assert!(rig.desk.due().is_some());
    cmds.extend(rig.desk.tick(&rig.m, rig.t));
    rig.run(cmds);
    assert!(
        rig.dev.writes.contains(&(a, Val::Int(11))),
        "{:?}",
        rig.dev.writes
    );
    assert_eq!(a.current(&rig.m), Some(Val::Int(11)));
    assert!(!rig.desk.pending.contains_key(&a));
    // A click on another control does the same.
    let c = rig.act(a, Val::Int(20), Phase::Drag);
    rig.run(c.into_iter().collect());
    let _ = rig.act(a, Val::Int(21), Phase::Drag);
    rig.click(Setting::Sbx, Val::On(false));
    let c = rig.desk.tick(&rig.m, rig.t);
    rig.run(c.into_iter().collect());
    assert_eq!(a.current(&rig.m), Some(Val::Int(21)));
}

/// Taps at about ten a second: one write each (the key-down's), none for the key-up, and each settles.
#[test]
fn key_taps_write_once_each_and_settle() {
    let mut rig = Rig::new();
    let s = Setting::EffectLevel(1);
    for i in 0..5 {
        let c = rig.act(s, Val::Int(10 + i), Phase::Drag);
        assert!(c.is_some(), "tap {i} writes at once");
        rig.run(c.into_iter().collect());
        rig.later(100);
        let (c, toast) = rig.desk.end_gesture(&mut rig.m, s, rig.t);
        assert!(c.is_none(), "the key-up writes nothing");
        assert!(toast.is_some(), "tap {i} is settled");
        assert!(rig.desk.pending.is_empty());
        assert_eq!(s.current(&rig.m), Some(Val::Int(10 + i)));
    }
    assert_eq!(rig.dev.writes.len(), 5);
    assert!(rig.desk.undo.is_some());
}

/// A key-up before the read-back came: the worker's answer settles it as it comes.
#[test]
fn a_key_up_before_the_read_back_leaves_it_to_the_answer() {
    let mut rig = Rig::new();
    let s = Setting::EffectLevel(1);
    let c = rig.act(s, Val::Int(10), Phase::Drag);
    let (none, toast) = rig.desk.end_gesture(&mut rig.m, s, rig.t);
    assert!(none.is_none() && toast.is_none());
    assert!(rig.desk.pending.contains_key(&s));
    rig.run(c.into_iter().collect());
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.m), Some(Val::Int(10)));
}

#[test]
fn overlapping_key_taps_wait_for_their_own_read_backs() {
    for s in [Setting::EqBand(0), Setting::MasterVolume] {
        let mut rig = Rig::new();
        let original = s.current(&rig.m).unwrap();
        let (one, two) = if s == Setting::EqBand(0) {
            (10, 20)
        } else {
            (45, 46)
        };
        let first = rig.act(s, Val::Int(one), Phase::Drag).unwrap();
        assert!(rig.desk.end_gesture(&mut rig.m, s, rig.t).0.is_none());
        rig.run(vec![Cmd::Read { user: false }]);
        assert!(rig.toast.is_none() && rig.desk.pending.contains_key(&s));
        let second = rig.act(s, Val::Int(two), Phase::Drag).unwrap();
        assert!(rig.desk.end_gesture(&mut rig.m, s, rig.t).0.is_none());
        rig.run(vec![first]);
        assert!(rig.toast.is_none());
        assert_eq!(rig.desk.pending[&s].val, Val::Int(two));
        rig.run(vec![second]);
        assert!(rig.toast.is_some() && !rig.desk.pending.contains_key(&s));
        assert_eq!(rig.desk.undo.unwrap().before, original);
    }
}

/// A value waiting when the keyboard leaves: it goes as the release.
#[test]
fn a_key_up_sends_a_waiting_value() {
    let mut rig = Rig::new();
    let s = Setting::EffectLevel(1);
    let mut cmds: Vec<Cmd> = rig.act(s, Val::Int(10), Phase::Drag).into_iter().collect();
    assert!(rig.act(s, Val::Int(11), Phase::Drag).is_none());
    let (c, _) = rig.desk.end_gesture(&mut rig.m, s, rig.t);
    cmds.extend(c);
    rig.run(cmds);
    assert_eq!(s.current(&rig.m), Some(Val::Int(11)));
    assert!(rig.desk.pending.is_empty());
}

/// A control that takes over from a held slider keeps the Undo step: the slider's own answer, flushed or settled
/// later, does not replace it.
#[test]
fn a_displaced_slider_does_not_take_the_undo_step() {
    let before = |rig: &Rig| rig.desk.undo.map(|u| u.setting);
    // Nothing waiting: the slider's write is on its way, a follow-up read settles it.
    let mut rig = Rig::new();
    let a = Setting::EffectLevel(1);
    let c = rig.act(a, Val::Int(10), Phase::Drag);
    rig.run(c.into_iter().collect());
    rig.click(Setting::Sbx, Val::On(false));
    assert_eq!(before(&rig), Some(Setting::Sbx));
    rig.later(2000);
    while rig.follow() {}
    assert!(rig.desk.pending.is_empty(), "{:?}", rig.desk.pending);
    assert_eq!(before(&rig), Some(Setting::Sbx));
    // A value waiting: it is flushed after the click and still leaves the click's step.
    let mut rig = Rig::new();
    let mut cmds: Vec<Cmd> = rig.act(a, Val::Int(10), Phase::Drag).into_iter().collect();
    assert!(rig.act(a, Val::Int(11), Phase::Drag).is_none());
    cmds.extend(rig.act(Setting::Sbx, Val::On(false), Phase::Click));
    cmds.extend(rig.desk.tick(&rig.m, rig.t));
    rig.run(cmds);
    assert_eq!(a.current(&rig.m), Some(Val::Int(11)));
    assert_eq!(before(&rig), Some(Setting::Sbx));
}

/// A flushed value is dropped, with its pending entry, when the G6 is no longer there to take it.
#[test]
fn a_flushed_value_is_not_sent_to_a_g6_that_went_away() {
    let mut rig = Rig::new();
    let (a, b) = (Setting::EffectLevel(1), Setting::EffectLevel(2));
    let _ = rig.act(a, Val::Int(10), Phase::Drag);
    let _ = rig.act(a, Val::Int(11), Phase::Drag);
    let _ = rig.act(b, Val::Int(10), Phase::Drag);
    rig.m.conn = Conn::Away("gone".into());
    assert!(rig.desk.tick(&rig.m, rig.t).is_none());
    assert!(!rig.desk.pending.contains_key(&a));
}

#[test]
fn a_waiting_drag_value_is_sent_when_its_time_comes() {
    let mut rig = Rig::new();
    let s = Setting::EqBand(3);
    assert!(rig.act(s, Val::Int(10), Phase::Drag).is_some());
    assert!(rig.act(s, Val::Int(20), Phase::Drag).is_none());
    assert!(rig.desk.due().is_some());
    rig.later(40);
    assert!(rig.desk.tick(&rig.m, rig.t).is_none());
    rig.later(41);
    let c = rig.desk.tick(&rig.m, rig.t);
    assert!(matches!(
        c,
        Some(Cmd::Write(Write {
            val: Val::Int(20),
            ..
        }))
    ));
    assert!(rig.desk.due().is_none());
    // A read-back of a write made during the drag leaves the value pending: the drag goes on.
    rig.run(c.into_iter().collect());
    assert!(rig.desk.pending.contains_key(&s));
    // A plain read doesn't settle a pending value either.
    rig.run(vec![Cmd::Read { user: false }]);
    assert!(rig.desk.pending.contains_key(&s));
    // Released on the value already sent: it goes again, and its read-back settles the control.
    let c = rig.act(s, Val::Int(20), Phase::Release);
    assert!(c.is_some());
    rig.run(c.into_iter().collect());
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.m), Some(Val::Int(20)));
}

#[test]
fn a_refused_write_springs_back_with_a_toast() {
    let mut rig = Rig::new();
    rig.dev.refuse = true;
    let was = Setting::Eq.current(&rig.m);
    rig.click(Setting::Eq, Val::On(was != Some(Val::On(true))));
    assert!(rig.desk.pending.is_empty());
    assert_eq!(Setting::Eq.current(&rig.desk.shown(&rig.m)), was);
    assert_eq!(
        rig.toast.as_deref(),
        Some("Equalizer was not changed: the write failed")
    );
    assert!(rig.desk.undo.is_none());
}

#[test]
fn a_read_back_with_another_value_springs_back_with_a_toast() {
    let mut rig = Rig::new();
    rig.dev.stubborn = true;
    let s = Setting::NoiseReduction;
    let was = s.current(&rig.m);
    rig.click(s, Val::Int(80));
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.desk.shown(&rig.m)), was);
    let t = rig.toast.clone().unwrap();
    assert!(
        t.starts_with("Noise reduction level was not set to 80 %: the G6 has "),
        "{t}"
    );
}

#[test]
fn a_side_effect_on_another_setting_is_just_the_read_back() {
    // On the G6, turning off the last SBX effect turns SBX off: the read-back says so and nothing springs back.
    let mut rig = Rig::new();
    let mut st = rig.dev.status.clone();
    let mut all = st.sbx.unwrap();
    for e in &mut all {
        e.enabled = Some(false);
    }
    all[0].enabled = Some(true);
    st.sbx = Some(all);
    st.sbx_enabled = Some(true);
    rig.dev.status = st.clone();
    rig.m = Model::with_status(st, None);
    let c = rig.act(Setting::EffectOn(0), Val::On(false), Phase::Click);
    rig.dev.status.sbx_enabled = Some(false);
    rig.run(c.into_iter().collect());
    assert_eq!(
        rig.toast.as_deref(),
        Some("SBX Surround turned off. Ctrl+Z undoes it.")
    );
    assert_eq!(rig.m.status.sbx_enabled, Some(false));
    assert!(rig.desk.pending.is_empty());
}

#[test]
fn the_g6_gone_drops_every_pending_write_and_shows_it_away() {
    let mut rig = Rig::new();
    let a = rig.act(Setting::EffectLevel(2), Val::Int(5), Phase::Drag);
    let b = rig.act(Setting::Sbx, Val::On(false), Phase::Click);
    assert_eq!(rig.desk.pending.len(), 2);
    rig.dev.gone = true;
    rig.run(a.into_iter().chain(b).collect());
    assert!(rig.desk.pending.is_empty());
    assert!(rig.desk.dragging().is_none());
    assert!(matches!(rig.m.conn, Conn::Away(_)));
    assert!(
        rig.toast
            .clone()
            .unwrap()
            .starts_with("The G6 is not connected")
    );
    // Away, nothing is sent and the control isn't shown changed.
    rig.dev.gone = false;
    assert!(rig.act(Setting::Sbx, Val::On(true), Phase::Click).is_none());
    assert!(rig.desk.pending.is_empty());
    assert!(rig.toast.clone().unwrap().contains("not connected"));
    assert_eq!(rig.dev.writes.len(), 0);
}

#[test]
fn a_windows_write_is_made_even_when_the_g6_read_fails() {
    let mut rig = Rig::new();
    rig.dev.read_gone = true;
    let s = Setting::MasterVolume;
    rig.click(s, Val::Int(42));
    assert_eq!(rig.dev.writes, [(s, Val::Int(42))]);
    let toast = rig.toast.clone().unwrap();
    assert!(!toast.contains("not made"), "{toast}");
    assert!(toast.contains("42"), "{toast}");
    assert!(rig.desk.pending.is_empty());
    // the G6 itself is shown away: a G6 setting is refused, not sent
    rig.click(Setting::Sbx, Val::On(false));
    assert!(rig.toast.clone().unwrap().contains("not connected"));
    assert_eq!(rig.dev.writes.len(), 1);
}

#[test]
fn undo_re_sends_the_old_value_as_a_new_write() {
    let mut rig = Rig::new();
    let s = Setting::EffectLevel(4);
    let was = s.current(&rig.m).unwrap();
    rig.click(s, Val::Int(7));
    assert_eq!(
        rig.desk.undo,
        Some(Undo {
            setting: s,
            before: was,
            after: Val::Int(7),
            on: crate::facts::output_of(&rig.m.status),
        })
    );
    let c = rig.desk.undo(&rig.m, rig.t).unwrap();
    assert!(matches!(c, Some(Cmd::Write(Write { val, .. })) if val == was));
    rig.run(c.into_iter().collect());
    assert_eq!(s.current(&rig.m), Some(was));
    assert_eq!(rig.dev.writes, [(s, Val::Int(7)), (s, was)]);
    assert!(
        rig.toast
            .clone()
            .unwrap()
            .starts_with("Undone: SBX Dialog+ set to")
    );
    // One step: nothing more to undo.
    assert!(rig.desk.undo(&rig.m, rig.t).is_err());
}

#[test]
fn undo_is_not_offered_for_the_output_or_direct_mode() {
    let mut rig = Rig::new();
    // The busy sample is on Headphones.
    rig.click(Setting::Output, Val::Int(0));
    assert_eq!(rig.m.status.output.as_deref(), Some("Speakers"));
    assert!(rig.desk.undo.is_none());
    assert_eq!(rig.toast.as_deref(), Some("Output set to Speakers."));
    rig.click(Setting::DirectMode, Val::On(true));
    assert!(rig.desk.undo.is_none());
}

#[test]
fn a_click_on_the_value_already_there_sends_nothing() {
    let mut rig = Rig::new();
    let v = Setting::Sbx.current(&rig.m).unwrap();
    assert!(rig.act(Setting::Sbx, v, Phase::Click).is_none());
    assert!(rig.desk.pending.is_empty());
}

#[test]
fn an_unanswered_output_keeps_the_requested_value_and_is_read_again() {
    let mut rig = Rig::new();
    // The busy sample is on Headphones.
    assert_eq!(rig.m.status.output.as_deref(), Some("Headphones"));
    rig.dev.silent_output = usize::MAX;
    let c = rig
        .act(Setting::Output, Val::Int(0), Phase::Click)
        .expect("a write");
    rig.run(vec![c]);
    // The read-back left the output out: the old one stays in the model for the picture, marked unanswered.
    assert_eq!(rig.m.status.output.as_deref(), Some("Headphones"));
    assert!(rig.m.output_unanswered());
    assert_eq!(Setting::Output.confirmed(Val::Int(0), &rig.m), None);
    // The control shows what was asked for, pending, and nothing is said: it is not a refusal yet.
    assert!(rig.desk.pending.contains_key(&Setting::Output));
    assert_eq!(
        Setting::Output.current(&rig.desk.shown(&rig.m)),
        Some(Val::Int(0))
    );
    assert_eq!(rig.toast, None);
    // The follow-ups are 1 s, 3 s and 7 s after the write.
    let start = rig.t;
    assert_eq!(rig.desk.settle_due(), Some(start + Duration::from_secs(1)));
    rig.later(1000);
    assert!(rig.follow(), "the 1 s read is due");
    assert!(rig.desk.pending.contains_key(&Setting::Output));
    assert_eq!(rig.toast, None);
    assert_eq!(rig.desk.settle_due(), Some(start + Duration::from_secs(3)));
    rig.later(2000);
    assert!(rig.follow(), "the 3 s read is due");
    assert!(rig.desk.pending.contains_key(&Setting::Output));
    assert_eq!(rig.toast, None);
    assert_eq!(rig.desk.settle_due(), Some(start + Duration::from_secs(7)));
    // The G6 answers on the last follow-up: the switch is confirmed, with the ordinary toast.
    rig.dev.silent_output = 0;
    rig.later(4000);
    assert!(rig.follow(), "the 7 s read is due");
    assert!(rig.desk.pending.is_empty());
    assert!(!rig.m.output_unanswered());
    assert_eq!(rig.m.status.output.as_deref(), Some("Speakers"));
    assert_eq!(rig.toast.as_deref(), Some("Output set to Speakers."));
    assert_eq!(rig.desk.settle_due(), None);
}

#[test]
fn the_output_switch_stays_put_while_an_sbx_level_is_written() {
    let mut rig = Rig::new();
    let out = Setting::Output.current(&rig.m);
    assert!(out.is_some());
    // While the level is being written the G6 answers the other output, once per read-back.
    rig.dev.wrong_output = 1;
    let s = Setting::EffectLevel(0);
    let c = rig.act(s, Val::Int(70), Phase::Drag).expect("a write");
    rig.run(vec![c]);
    assert_eq!(Setting::Output.current(&rig.desk.shown(&rig.m)), out);
    rig.dev.wrong_output = 1;
    rig.later(100);
    let c = rig.act(s, Val::Int(60), Phase::Release);
    rig.run(c.into_iter().collect());
    assert_eq!(Setting::Output.current(&rig.desk.shown(&rig.m)), out);
    assert_eq!(s.current(&rig.desk.shown(&rig.m)), Some(Val::Int(60)));
    // The follow-up read, with no write, has the real output: still the same, and nothing is pending.
    rig.later(8000);
    while rig.follow() {
        rig.later(8000);
    }
    assert_eq!(Setting::Output.current(&rig.m), out);
    assert!(!rig.m.stale);
}

#[test]
fn an_output_write_in_the_same_turn_is_believed() {
    let mut rig = Rig::new();
    let was = rig.m.status.output.clone();
    let to = if was.as_deref() == Some("Speakers") {
        1
    } else {
        0
    };
    let a = rig
        .act(Setting::Output, Val::Int(to), Phase::Click)
        .expect("a write");
    let b = rig
        .act(Setting::EffectLevel(0), Val::Int(30), Phase::Click)
        .expect("a write");
    rig.run(vec![a, b]);
    assert_eq!(
        rig.m.status.output.as_deref(),
        Some(crate::facts::OUTPUTS[to as usize])
    );
    assert!(rig.desk.output_check.is_none());
}

/// The doubted output is read again even while a lighting effect holds the quiet reads, and after the quiet
/// refreshes have been used up.
#[test]
fn a_doubted_output_is_read_again_whatever_holds_the_quiet_reads() {
    for (hold, used_up) in [(true, false), (false, true)] {
        let mut rig = Rig::new();
        rig.desk.hold_reads(hold);
        if used_up {
            rig.desk.refreshes = REFRESH_TRIES;
        }
        let was = rig.m.status.output.clone();
        rig.dev.wrong_output = 1;
        rig.click(Setting::EffectLevel(0), Val::Int(30));
        assert_eq!(rig.m.status.output, was);
        assert!(rig.desk.output_check.is_some());
        let due = rig.desk.settle_due().expect("a read is due");
        rig.t = due;
        assert!(rig.follow(), "hold {hold}, used up {used_up}");
        assert_eq!(rig.m.status.output, was);
        assert!(rig.desk.output_check.is_none());
    }
}

#[test]
fn a_read_the_user_asked_for_is_believed_and_a_mixer_write_casts_no_doubt() {
    let mut rig = Rig::new();
    let was = rig.m.status.output.clone();
    let other = if was.as_deref() == Some("Speakers") {
        "Headphones"
    } else {
        "Speakers"
    };
    rig.dev.status.output = Some(other.into());
    let w = rig
        .act(Setting::EffectLevel(0), Val::Int(30), Phase::Click)
        .expect("a write");
    rig.run(vec![w, Cmd::Read { user: true }]);
    assert_eq!(rig.m.status.output.as_deref(), Some(other));
    assert!(rig.desk.output_check.is_none());
}

#[test]
fn an_output_changed_elsewhere_shows_after_the_follow_up_read() {
    let mut rig = Rig::new();
    // a setting of no output: one kept per output would be refused, and the output shown at once
    let s = Setting::Aec;
    let on = s.current(&rig.m) == Some(Val::On(true));
    let was = rig.m.status.output.clone();
    let other = if was.as_deref() == Some("Speakers") {
        "Headphones"
    } else {
        "Speakers"
    };
    rig.dev.status.output = Some(other.into());
    rig.click(s, Val::On(!on));
    assert_eq!(rig.dev.writes.len(), 1);
    assert_eq!(rig.m.status.output, was);
    rig.later(8000);
    while rig.follow() {
        rig.later(8000);
    }
    assert_eq!(rig.m.status.output.as_deref(), Some(other));
}

#[test]
fn a_g6_that_never_answers_says_so_once_and_never_calls_it_refused() {
    let mut rig = Rig::new();
    rig.dev.silent_output = usize::MAX;
    let c = rig
        .act(Setting::Output, Val::Int(0), Phase::Click)
        .expect("a write");
    rig.run(vec![c]);
    // The three follow-up reads go, each with nothing said.
    for gap in [1000, 2000, 4000] {
        rig.later(gap);
        assert!(rig.follow(), "a follow-up read is due");
        assert!(rig.desk.pending.contains_key(&Setting::Output));
        assert_eq!(rig.toast, None);
    }
    // Nothing more is asked, and at 8 s the desk gives up once.
    assert_eq!(rig.desk.settle_due(), Some(rig.t + Duration::from_secs(1)));
    rig.later(1000);
    assert!(rig.desk.follow_up(rig.t).is_none());
    let t = rig
        .desk
        .timed_out(&mut rig.m, rig.t)
        .expect("one toast at the end");
    assert_eq!(t.text, "Output: the G6 hasn't confirmed the change yet.");
    assert_eq!(t.setting, Some(Setting::Output));
    assert!(!t.text.contains("was not set"));
    assert!(rig.desk.pending.is_empty());
    // What the device last reported stays; nothing is left pending.
    assert_eq!(
        Setting::Output.current(&rig.desk.shown(&rig.m)),
        Some(Val::Int(1))
    );
    assert!(rig.desk.timed_out(&mut rig.m, rig.t).is_none());
}

#[test]
fn startup_with_a_cache_shows_its_values_inert_until_the_read() {
    let mut cached = Sample::Live.model();
    cached.conn = Conn::Cached;
    assert_eq!(Setting::Output.current(&cached), Some(Val::Int(0)));
    // Every device control is drawn but nothing can be written yet.
    for page in Page::ALL {
        let out = frame_of(&cached, page);
        assert!(
            out.hits.iter().all(|(h, _)| setting_of(h).is_none()),
            "{page:?}"
        );
        if page == Page::Playback {
            assert!(out.hits.iter().any(|(h, _)| h == Hit::Inert(Why::Reading)));
        }
    }
    // The first read replaces the cache and the controls come alive on the read's values.
    cached.apply(Ok(Sample::Busy.model().status), None);
    assert_eq!(cached.conn, Conn::Connected);
    let out = frame_of(&cached, Page::Playback);
    assert!(
        out.hits
            .rect_of(Hit::Set(Setting::Output, Val::Int(1)))
            .is_some()
    );
}

#[test]
fn the_colour_is_kept_as_written_because_the_g6_cannot_say() {
    let mut rig = Rig::new();
    // With no colour known, the light can't be turned on: there is no colour to send.
    rig.m.status.rgb_enabled = Some(false);
    assert!(
        rig.act(Setting::Lighting, Val::On(true), Phase::Click)
            .is_none()
    );
    assert!(rig.toast.as_deref().unwrap().contains("pick a colour"));
    rig.click(Setting::Colour, rgb_val([255, 255, 255]));
    assert_eq!(rig.m.colour, Some([255, 255, 255]));
    assert_eq!(rig.m.status.rgb_enabled, Some(true));
    assert!(
        rig.toast.as_deref().unwrap().contains("not read back"),
        "{:?}",
        rig.toast
    );
    assert_eq!(rig.dev.sent.len(), 9);
    // Off, then on again: the colour written last is sent again.
    rig.click(Setting::Lighting, Val::On(false));
    rig.click(Setting::Lighting, Val::On(true));
    assert_eq!(rig.dev.sent.len(), 9 + 1 + 9);
    assert_eq!(rig.dev.sent[10..], rig.dev.sent[..9]);
    assert_eq!(rig.m.status.rgb_enabled, Some(true));
}

// ---- through the drawn window: the regions a frame records are what a click acts on ----

use crate::frame::{FrameIn, FrameOut, draw_frame, popup_area};
use crate::fx::Fx;
use crate::intent::rgb_of;
use crate::intent::rgb_val;
use crate::intent::test_device::hex_reports;
use crate::kit::{Hit, Saved, Why};
use crate::levels::Meters;
use crate::model::Page;
use crate::pick::{self, ColourPick, Press};
use mdshared_text::Bitmap;
use mdshared_ui::colour_picker::Outcome as ColourOutcome;
use mdshared_ui::gfx::{Gfx, Painter};
use mdshared_ui::keys::{KeyName, Mods};

fn draw_page(m: &Model, page: Page, fx: &mut Fx) -> FrameOut {
    draw_page_gear(m, page, fx, None)
}

fn draw_page_gear(m: &Model, page: Page, fx: &mut Fx, gear: Option<u8>) -> FrameOut {
    let mut bmp = Bitmap::new(1100, 2400);
    let mut gfx = Gfx::new();
    let meters = Meters::none();
    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
    let input = FrameIn {
        update: None,
        gear,
        model: m,
        pal: mdshared_ui::theme::LIGHT,
        page,
        size: (1100.0, 2400.0),
        scroll: 0.0,
        maximized: false,
        hover: None,
        pointer: None,
        now: std::time::Instant::now(),
        pressed: None,
        dragging: None,
        focus: None,
        back: false,
        frosted: false,
        meters: &meters,
    };
    draw_frame(&mut p, &input, None, fx)
}

fn frame_of(m: &Model, page: Page) -> FrameOut {
    draw_page(m, page, &mut Fx::still())
}

/// The setting a region writes, if it writes one.
fn setting_of(h: Hit) -> Option<Setting> {
    match h {
        Hit::Set(s, _) | Hit::Slide(s) | Hit::Tone(s) | Hit::Handle(s) | Hit::Open(s) => Some(s),
        _ => None,
    }
}

/// The settings with a live control and the reasons shown on inert ones, over every page and open gear of the busy
/// sample (Music runs, its colour switch live) and a copy pulsing (the period's buttons) with no endpoint default.
fn controls_on(os: crate::os::Os) -> (HashSet<Setting>, HashSet<Why>) {
    let mut busy = Sample::Busy.model();
    busy.os = os;
    let mut pulsing = busy.clone();
    pulsing.effect = Some(g6_proto::effects::Effect::Pulsate);
    // Smart Vol on, so its mode's dropdown is live (the busy sample has it off: inert there).
    if let Some(sbx) = pulsing.status.sbx.as_mut() {
        sbx[g6_proto::model::SbxControl::SmartVolume.index()].enabled = Some(true);
    }
    // An endpoint that is already the default has nothing to write (Why::AlreadyDefault).
    if let Some(mx) = pulsing.mixer.as_mut() {
        mx.defaults = [Some((false, false)); crate::model::OS_ENDPOINTS];
    }
    let mut live = HashSet::new();
    let mut why = HashSet::new();
    for m in [&busy, &pulsing] {
        // Each endpoint's system settings show under its row while its gear is open.
        let gears = std::iter::once(None).chain((0..crate::model::OS_ENDPOINTS as u8).map(Some));
        for (page, gear) in Page::ALL
            .into_iter()
            .flat_map(|p| gears.clone().map(move |g| (p, g)))
        {
            for (h, _) in draw_page_gear(m, page, &mut Fx::still(), gear).hits.iter() {
                live.extend(setting_of(h));
                if let Hit::Inert(w) = h {
                    why.insert(w);
                }
            }
        }
    }
    (live, why)
}

#[test]
fn every_setting_has_a_live_control_and_the_rest_say_why_not() {
    let (live, why) = controls_on(crate::os::Os::WINDOWS);
    for s in Setting::all() {
        assert!(live.contains(&s), "{s:?} has no control");
    }
    // Windows' volumes and mutes and the speaker setup stay read only; an endpoint already default has no write.
    for w in [Why::Windows, Why::SpeakerSetup, Why::AlreadyDefault] {
        assert!(why.contains(&w), "{w:?}");
    }
}

/// macOS has an endpoint's format, balance and default device, but no communication role, speaker setup, monitoring
/// or Music: those have no control at all rather than an inert one.
#[test]
fn macos_shows_only_the_settings_it_can_write() {
    let (live, why) = controls_on(crate::os::Os::MACOS);
    for s in Setting::all() {
        // Music follows the playback meter, which macOS doesn't have.
        let absent = matches!(
            s,
            Setting::SpeakerSetup
                | Setting::DefaultComm(_)
                | Setting::MusicWheel
                | Setting::MonitoringMute(_)
                | Setting::MonitoringLevel(_)
        );
        assert_eq!(live.contains(&s), !absent, "{s:?}");
    }
    assert!(!why.contains(&Why::SpeakerSetup));
    assert!(why.contains(&Why::AlreadyDefault));
}

/// A system without a backend shows none of its settings: no gear, no speaker setup, no monitoring, no Music.
#[test]
fn a_system_without_a_backend_shows_none_of_its_settings() {
    let (live, _) = controls_on(crate::os::Os::OTHER);
    for s in Setting::all() {
        let system = matches!(
            s,
            Setting::PlaybackQuality
                | Setting::RecordingQuality(_)
                | Setting::SpeakerSetup
                | Setting::Balance(_)
                | Setting::DefaultDevice(_)
                | Setting::DefaultComm(_)
                | Setting::MusicWheel
                | Setting::MonitoringMute(_)
                | Setting::MonitoringLevel(_)
        );
        assert_eq!(live.contains(&s), !system, "{s:?}");
    }
}

/// Linux (ALSA through amixer) has the volumes, mutes and monitoring, and none of the endpoint gear, speaker setup or
/// Music yet.
#[test]
fn linux_shows_monitoring_but_no_gear() {
    let (live, _) = controls_on(crate::os::Os::LINUX);
    for s in Setting::all() {
        let absent = matches!(
            s,
            Setting::PlaybackQuality
                | Setting::RecordingQuality(_)
                | Setting::SpeakerSetup
                | Setting::Balance(_)
                | Setting::DefaultDevice(_)
                | Setting::DefaultComm(_)
                | Setting::MusicWheel
        );
        assert_eq!(live.contains(&s), !absent, "{s:?}");
    }
}

/// On Windows the speaker test has a button per speaker of Windows' setup (5.1 in the busy sample) and one for all
/// (macOS has none); the Recording page has Voice Morph's Test; the Lighting page saves swatches and profiles and applies saved ones.
#[test]
fn the_test_sounds_and_saved_lighting_have_their_buttons() {
    use crate::kit::{ALL_SPEAKERS, Job};
    let runs = |m: &Model, page: Page| -> Vec<Job> {
        frame_of(m, page)
            .hits
            .iter()
            .filter_map(|(h, _)| match h {
                Hit::Run(j) => Some(j),
                _ => None,
            })
            .collect()
    };
    let mut m = Sample::Busy.model();
    m.os = crate::os::Os::WINDOWS;
    let play = runs(&m, Page::Playback);
    let speakers: Vec<&str> = play
        .iter()
        .filter_map(|j| match j {
            Job::SpeakerTest(k) if *k != ALL_SPEAKERS => {
                Some(g6_osaudio::signal::SPEAKER_BITS[usize::from(*k)].1)
            }
            _ => None,
        })
        .collect();
    assert_eq!(speakers, ["FL", "FR", "C", "LFE", "SL", "SR"]);
    assert!(play.contains(&Job::SpeakerTest(ALL_SPEAKERS)));
    assert!(runs(&m, Page::Microphone).contains(&Job::VoiceTest));
    // macOS has neither test sound: no button for either.
    let mut mac = m.clone();
    mac.os = crate::os::Os::MACOS;
    assert!(
        !runs(&mac, Page::Playback)
            .iter()
            .any(|j| matches!(j, Job::SpeakerTest(_)))
    );
    assert!(!runs(&mac, Page::Microphone).contains(&Job::VoiceTest));
    m.saved
        .save_profile(g6_device::lighting_store::LightingProfile {
            name: "A".into(),
            rgb: Some([1, 2, 3]),
            ..Default::default()
        })
        .unwrap();
    let light = runs(&m, Page::Lighting);
    for j in [
        Job::SaveSwatch,
        Job::RemoveSwatch,
        Job::SaveLighting,
        Job::ApplyLighting(Saved::of("A")),
        Job::DeleteLighting(Saved::of("A")),
    ] {
        assert!(light.contains(&j), "{j:?}");
    }
}

#[test]
fn the_mixer_strips_write_windows_and_the_lower_row_writes_hid() {
    let mut m = Sample::Busy.model();
    m.os = crate::os::Os::WINDOWS;
    let out = frame_of(&m, Page::Mixer);
    let written: std::collections::HashSet<Setting> =
        out.hits.iter().filter_map(|(h, _)| setting_of(h)).collect();
    let mut want: std::collections::HashSet<Setting> = [
        Setting::Output,
        Setting::MicBoost,
        Setting::DirectMode,
        Setting::MasterVolume,
        Setting::MasterMute,
    ]
    .into_iter()
    .collect();
    want.extend((0..5).map(Setting::RecordingVolume));
    want.extend((0..5).map(Setting::RecordingMute));
    want.extend((0..4).map(Setting::MonitoringMute));
    want.extend((0..4).map(Setting::MonitoringLevel));
    // Balance and "Set Default" are behind each endpoint's gear on Playback and Recording, not here.
    assert_eq!(written, want);
    // "Mute mix" is the one strip-like control that stays Windows' own.
    assert!(out.hits.iter().any(|(h, _)| h == Hit::Inert(Why::Windows)));
}

/// Without a playback meter (macOS) there is no Music: the segment has Off, Pulsate and Cycle, and no Music switch,
/// even while the G6 runs Music (set from elsewhere).
#[test]
fn without_a_meter_the_lighting_has_no_music() {
    let mut m = Sample::Busy.model();
    m.os = crate::os::Os::MACOS;
    assert_eq!(m.effect, Some(g6_proto::effects::Effect::Music));
    let out = frame_of(&m, Page::Lighting);
    let has = |want: Hit| out.hits.iter().any(|(h, _)| h == want);
    for k in 0..3 {
        assert!(has(Hit::Set(Setting::Effect, Val::Int(k))), "choice {k}");
    }
    assert!(!has(Hit::Set(Setting::Effect, Val::Int(3))));
    assert!(!out.hits.iter().any(|(h, _)| matches!(
        h,
        Hit::Set(Setting::MusicWheel, _) | Hit::Inert(Why::NeedsMusic)
    )));
}

/// The Lighting page's effect segment is the window's own stream: live with the G6 there, inert with the reason
/// when it is away or still being read. Music's colour switch is live only while Music runs.
#[test]
fn the_lighting_effects_are_live_with_the_g6_and_music_s_switch_waits_for_music() {
    // Music running: every choice of the segment writes, and the colour switch is live just below it.
    let mut music = Sample::Busy.model();
    music.os = crate::os::Os::WINDOWS;
    assert_eq!(music.effect, Some(g6_proto::effects::Effect::Music));
    let out = frame_of(&music, Page::Lighting);
    for k in 0..4 {
        assert!(
            out.hits
                .iter()
                .any(|(h, _)| h == Hit::Set(Setting::Effect, Val::Int(k))),
            "choice {k}"
        );
    }
    assert!(
        out.hits
            .iter()
            .any(|(h, _)| h == Hit::Set(Setting::MusicWheel, Val::On(false))),
        "the switch asks for the other state"
    );

    // No effect: the switch is inert and says what it needs, and Off is what the segment is on.
    let mut idle = music.clone();
    idle.effect = None;
    let out = frame_of(&idle, Page::Lighting);
    assert!(
        out.hits
            .iter()
            .any(|(h, _)| h == Hit::Inert(Why::NeedsMusic))
    );
    assert!(
        !out.hits
            .iter()
            .any(|(h, _)| matches!(h, Hit::Set(Setting::MusicWheel, _)))
    );
    assert_eq!(Setting::Effect.current(&idle), Some(Val::Int(0)));

    // The period buttons are live only for Pulsate and Cycle; Music and Off say what they need.
    for (effect, live) in [
        (Some(g6_proto::effects::Effect::Pulsate), true),
        (Some(g6_proto::effects::Effect::Cycle), true),
        (Some(g6_proto::effects::Effect::Music), false),
        (None, false),
    ] {
        let mut m = music.clone();
        m.effect = effect;
        let out = frame_of(&m, Page::Lighting);
        for k in 0..2 {
            assert_eq!(
                out.hits
                    .iter()
                    .any(|(h, _)| h == Hit::Set(Setting::EffectPeriod, Val::Int(k))),
                live,
                "{effect:?} {k}"
            );
        }
        assert_eq!(
            out.hits
                .iter()
                .any(|(h, _)| h == Hit::Inert(Why::NeedsPeriodEffect)),
            !live,
            "{effect:?}"
        );
    }

    // Away or still reading: the segment writes nothing, as every other device control.
    for (conn, why) in [
        (Conn::Away("No G6 could be found.".into()), Why::Away),
        (Conn::Reading, Why::Reading),
    ] {
        let mut m = Sample::Busy.model();
        m.conn = conn;
        let out = frame_of(&m, Page::Lighting);
        assert!(
            out.hits.iter().any(|(h, _)| h == Hit::Inert(why)),
            "{why:?}"
        );
        assert!(
            !out.hits.iter().any(|(h, _)| matches!(
                h,
                Hit::Set(
                    Setting::Effect | Setting::EffectPeriod | Setting::MusicWheel,
                    _
                )
            )),
            "{why:?}"
        );
    }
}

#[test]
fn a_master_volume_drag_is_throttled_and_the_release_is_sent() {
    let mut rig = Rig::new();
    let s = Setting::MasterVolume;
    let mut cmds = Vec::new();
    // 100 moves, 4 ms apart: 400 ms of dragging.
    for i in 0..100 {
        cmds.extend(rig.act(s, Val::Int(i), Phase::Drag));
        rig.later(4);
        cmds.extend(rig.desk.tick(&rig.m, rig.t));
    }
    let during = cmds.len();
    // The first move goes at once, the rest are throttled.
    assert!((2..=6).contains(&during), "{during} writes");
    cmds.extend(rig.act(s, Val::Int(99), Phase::Release));
    assert!(matches!(
        cmds.last(),
        Some(Cmd::Write(Write {
            val: Val::Int(99),
            ..
        }))
    ));
    rig.run(cmds);
    // The worker merged what waited: one OS write, the last value, read back from Windows.
    assert_eq!(rig.dev.writes, [(s, Val::Int(99))]);
    assert!(rig.dev.sent.is_empty(), "nothing went to HID");
    assert!(
        matches!(
            rig.dev.os_writes.last(),
            Some(OsWrite::EndpointVolume { percent: 99, .. })
        ),
        "{:?}",
        rig.dev.os_writes
    );
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.m), Some(Val::Int(99)));
    assert_eq!(
        rig.toast.as_deref(),
        Some("Master volume set to 99 %. Ctrl+Z undoes it.")
    );
}

/// A stepped volume that reads back a step away (98 asked, 100 read) is taken, and Undo remembers the 100 it
/// left, so Ctrl+Z still works.
#[test]
fn a_stepped_volume_is_taken_and_undo_keeps_what_was_read() {
    let mut rig = Rig::new();
    let s = Setting::RecordingVolume(1);
    let mx = rig.dev.mixer.as_mut().unwrap();
    mx.recording[1].slack = Some(3);
    mx.recording[1].volume = Some(40);
    rig.m = Model::with_status(rig.dev.status.clone(), rig.dev.mixer.clone());
    rig.dev.quantize = Some(Val::Int(100));
    rig.click(s, Val::Int(98));
    let toast = rig.toast.clone().unwrap_or_default();
    assert!(!toast.contains("was not set"), "{toast}");
    assert_eq!(s.current(&rig.m), Some(Val::Int(100)));
    let u = rig.desk.undo.expect("an undo");
    assert_eq!((u.before, u.after), (Val::Int(40), Val::Int(100)));
    rig.dev.quantize = None;
    let c = rig.desk.undo(&rig.m, rig.t).expect("undoable");
    rig.run(c.into_iter().collect());
    assert_eq!(s.current(&rig.m), Some(Val::Int(40)));
}

/// Linux's clock source not following Direct mode is said as it is: not as "Direct Mode was not changed", and not
/// replaced by the read-back's failure.
#[test]
fn a_clock_source_failure_is_said_as_it_is() {
    use g6_osaudio::clock::ClockError;
    let mut rig = Rig::new();
    rig.dev.status.direct_mode = Some(false);
    rig.m = Model::with_status(rig.dev.status.clone(), rig.dev.mixer.clone());
    rig.dev.clock_fail = Some(ClockError::not_set("amixer: busy"));
    rig.click(Setting::DirectMode, Val::On(true));
    let toast = rig.toast.clone().unwrap_or_default();
    assert!(
        toast.starts_with("Direct mode was turned on on the G6, but the clock source was not set to 'Stereo Direct' (amixer: busy)."),
        "{toast}"
    );
    assert!(!toast.contains("was not changed"), "{toast}");
    // the read after the write fails: the clock error stays
    let mut rig = Rig::new();
    rig.dev.status.direct_mode = Some(true);
    rig.m = Model::with_status(rig.dev.status.clone(), rig.dev.mixer.clone());
    rig.dev.clock_fail = Some(ClockError {
        why: "read back failed".into(),
        unverified: true,
        unconfirmed: None,
    });
    rig.dev.failed_reads = 5;
    rig.click(Setting::DirectMode, Val::On(false));
    let toast = rig.toast.clone().unwrap_or_default();
    assert!(
        toast.starts_with("Direct mode was turned off on the G6 and the clock source was sent 'DSP Clock', but it could not be verified"),
        "{toast}"
    );
    assert!(!toast.contains("not connected"), "{toast}");
}

#[test]
fn a_mute_click_is_reconciled_from_the_mixer_read_back() {
    let mut rig = Rig::new();
    let was = Setting::MasterMute.current(&rig.m).unwrap();
    let Val::On(was_on) = was else {
        panic!("not a switch")
    };
    rig.click(Setting::MasterMute, Val::On(!was_on));
    assert!(rig.dev.sent.is_empty(), "nothing went to HID");
    assert_eq!(rig.dev.writes, [(Setting::MasterMute, Val::On(!was_on))]);
    assert!(rig.desk.pending.is_empty());
    assert_eq!(Setting::MasterMute.current(&rig.m), Some(Val::On(!was_on)));
    assert_eq!(
        rig.toast.as_deref(),
        Some(if was_on {
            "Master mute turned off. Ctrl+Z undoes it."
        } else {
            "Master mute turned on. Ctrl+Z undoes it."
        })
    );
    // Undo goes back through the same Core Audio path.
    let c = rig.desk.undo(&rig.m, rig.t).unwrap();
    assert!(c.is_some());
    rig.run(c.into_iter().collect());
    assert_eq!(Setting::MasterMute.current(&rig.m), Some(was));
}

#[test]
fn a_refused_os_write_springs_back_with_a_toast() {
    let mut rig = Rig::new();
    rig.dev.refuse = true;
    let s = Setting::MasterVolume;
    let was = s.current(&rig.m);
    rig.click(s, Val::Int(62));
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.desk.shown(&rig.m)), was);
    assert_eq!(
        rig.toast.as_deref(),
        Some("Master volume was not changed: the write failed")
    );
    assert!(rig.desk.undo.is_none());
}

#[test]
fn a_stubborn_windows_mixer_springs_back_with_a_toast() {
    let mut rig = Rig::new();
    rig.dev.stubborn = true;
    let s = Setting::RecordingVolume(1);
    let was = s.current(&rig.m);
    rig.click(s, Val::Int(20));
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.desk.shown(&rig.m)), was);
    assert!(
        rig.toast
            .clone()
            .unwrap()
            .starts_with("External Mic volume was not set to 20 %: "),
        "{:?}",
        rig.toast
    );
}

#[test]
fn an_audio_quality_choice_sets_windows_format_and_reads_it_back() {
    use crate::intent::format_val;
    use g6_osaudio::{DeviceFormat, Flow};
    let mut rig = Rig::new();
    let s = Setting::PlaybackQuality;
    // 24 bit, 96 kHz from the list: the endpoint took it in a 32-bit container, for the 5.1 mask.
    let want = DeviceFormat::pcm(6, 24, 24, 96_000);
    let v = format_val(&want);
    assert!(
        s.options_in(&rig.m)
            .iter()
            .any(|(l, o)| *o == v && l == "24 bit, 96 kHz")
    );
    rig.click(s, v);
    assert!(rig.dev.sent.is_empty(), "nothing went to HID");
    assert_eq!(
        rig.dev.os_writes,
        [OsWrite::DeviceFormat {
            flow: Flow::Playback,
            endpoint: None,
            format: DeviceFormat {
                container: 32,
                mask: 0x60F,
                ..want
            },
        }]
    );
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.m), Some(v));
    assert_eq!(s.text(v), "24 bit, 96 kHz");
    // The mic's labels name the channels, and its write goes to the External Mic endpoint.
    let mic = Setting::RecordingQuality(1);
    let v = format_val(&DeviceFormat::pcm(2, 16, 16, 44_100));
    assert_eq!(mic.text(v), "2 channel, 16 bit, 44.1 kHz");
    rig.click(mic, v);
    assert!(matches!(
        rig.dev.os_writes.last(),
        Some(OsWrite::DeviceFormat { flow: Flow::Recording, endpoint: Some(e), .. }) if e == "External Mic"
    ));
    assert_eq!(mic.current(&rig.m), Some(v));
    // Other Input: each endpoint its own, by name.
    for (i, name) in [(0u8, "Line In"), (2, "SPDIF In"), (3, "What U Hear")] {
        let s = Setting::RecordingQuality(i);
        let v = format_val(&DeviceFormat::pcm(2, 24, 24, 96_000));
        assert_eq!(s.label(), format!("{name} audio quality"));
        rig.click(s, v);
        assert!(matches!(
            rig.dev.os_writes.last(),
            Some(OsWrite::DeviceFormat { flow: Flow::Recording, endpoint: Some(e), .. }) if e == name
        ));
        assert_eq!(s.current(&rig.m), Some(v));
    }
    // An endpoint Windows gave no formats for writes nothing.
    let mut m = rig.m.clone();
    m.mixer.as_mut().unwrap().recording_formats[2] = None;
    assert!(Setting::RecordingQuality(2).target(v, &m).is_err());
}

#[test]
fn an_audio_quality_windows_kept_springs_back() {
    let mut rig = Rig::new();
    rig.dev.stubborn = true;
    let s = Setting::PlaybackQuality;
    let was = s.current(&rig.m);
    let v = crate::intent::format_val(&g6_osaudio::DeviceFormat::pcm(6, 16, 16, 192_000));
    rig.click(s, v);
    assert!(rig.desk.pending.is_empty());
    assert_eq!(s.current(&rig.desk.shown(&rig.m)), was);
    let t = rig.toast.clone().unwrap();
    assert!(
        t.starts_with("Playback audio quality was not set to 16 bit, 192 kHz: "),
        "{t}"
    );
    // A format the endpoint doesn't list is refused before anything is written.
    let odd = crate::intent::format_val(&g6_osaudio::DeviceFormat::pcm(6, 32, 32, 8_000));
    assert!(s.target(odd, &rig.m).is_err());
}

#[test]
fn away_or_not_read_nothing_writes() {
    let away = Sample::Away.model();
    let mut starting = Model::starting();
    starting.status = Sample::Live.model().status;
    for (m, why) in [(away, Why::Away), (starting, Why::Reading)] {
        for page in Page::ALL {
            let out = frame_of(&m, page);
            assert!(
                out.hits.iter().all(|(h, _)| setting_of(h).is_none()),
                "{page:?}"
            );
            if page == Page::Sbx {
                assert!(out.hits.iter().any(|(h, _)| h == Hit::Inert(why)));
            }
        }
    }
}

#[test]
fn a_click_on_the_drawn_switch_sends_the_cli_reports_and_the_switch_follows() {
    let mut rig = Rig::new();
    let out = frame_of(&rig.m, Page::Playback);
    // The busy sample has Direct mode off: its switch asks for on.
    let hit = Hit::Set(Setting::DirectMode, Val::On(true));
    assert!(out.hits.rect_of(hit).is_some());
    let Hit::Set(s, v) = hit else { unreachable!() };
    rig.click(s, v);
    assert_eq!(
        rig.dev.sent.iter().map(hex).collect::<Vec<_>>(),
        ["5a3903000501", "5a390101"]
    );
    // Drawn again from the read-back, the switch now asks for off.
    let out = frame_of(&rig.m, Page::Playback);
    assert!(out.hits.rect_of(Hit::Set(s, Val::On(false))).is_some());
    // A segment of the output, in the sidebar: the other output.
    assert!(
        out.hits
            .rect_of(Hit::Set(Setting::Output, Val::Int(0)))
            .is_some()
    );
    // The sidebar's speaker icon is a mute switch; the busy sample's master is not muted.
    assert!(
        out.hits
            .rect_of(Hit::Set(Setting::MasterMute, Val::On(true)))
            .is_some()
    );
}

#[test]
fn the_noise_reduction_switch_follows_95_04_not_the_voice_clarity_bit() {
    let mut rig = Rig::new();
    let mut st = rig.dev.status.clone();
    st.voice_clarity = Some(true);
    let mut r = st.recording.unwrap_or_default();
    r.noise_reduction = Some(false);
    r.acoustic_echo_cancellation = Some(true);
    st.recording = Some(r);
    rig.dev.status = st.clone();
    rig.m.status = st;
    let s = Setting::NoiseReductionSwitch;
    // The bit is on, but the switch shows the noise reduction switch: off, and a click asks for on.
    assert_eq!(s.current(&rig.m), Some(Val::On(false)));
    let out = frame_of(&rig.m, Page::Microphone);
    assert!(out.hits.rect_of(Hit::Set(s, Val::On(true))).is_some());
    rig.click(s, Val::On(true));
    assert_eq!(
        rig.dev.sent.iter().map(hex).collect::<Vec<_>>(),
        ["5a12070195040000803f", "5a1103019504"]
    );
    // Read back on: no spring-back, no toast, the switch now asks for off.
    assert!(rig.desk.pending.is_empty());
    assert_eq!(
        rig.toast.as_deref(),
        Some("Noise reduction turned on. Ctrl+Z undoes it.")
    );
    assert_eq!(s.current(&rig.desk.shown(&rig.m)), Some(Val::On(true)));
    let out = frame_of(&rig.m, Page::Microphone);
    assert!(out.hits.rect_of(Hit::Set(s, Val::On(false))).is_some());
}

#[test]
fn the_voice_dropdown_needs_voice_morph_on() {
    let mut m = Sample::Busy.model();
    let out = frame_of(&m, Page::Microphone);
    assert!(
        out.hits
            .rect_of(Hit::Open(Setting::VoiceMorphVoice))
            .is_some()
    );
    assert!(
        out.hits
            .rect_of(Hit::Set(Setting::VoiceMorph, Val::On(false)))
            .is_some()
    );
    Setting::VoiceMorph.put(Val::On(false), &mut m);
    let out = frame_of(&m, Page::Microphone);
    assert!(
        out.hits
            .rect_of(Hit::Open(Setting::VoiceMorphVoice))
            .is_none()
    );
    assert!(
        out.hits
            .iter()
            .any(|(h, _)| h == Hit::Inert(Why::NeedsVoiceMorph))
    );
    assert!(
        out.hits
            .rect_of(Hit::Set(Setting::VoiceMorph, Val::On(true)))
            .is_some()
    );
}

// ---- the colour picker: the toolkit's picker over the Lighting page, its colours through the desk ----

/// The picker open over the Lighting page, driven as `app::App` drives it: the toolkit's press, drag, release
/// and keys, the desk's three phases, and `pick::on_close` for what a close writes.
struct Open {
    rig: Rig,
    pick: ColourPick,
}

impl Open {
    /// With a red light set first, so a cancel has the colour from before the open to go back to.
    fn new() -> Open {
        let mut rig = Rig::new();
        rig.click(Setting::Colour, rgb_val([255, 0, 0]));
        let out = frame_of(&rig.m, Page::Lighting);
        let anchor = out
            .hits
            .rect_of(Hit::Open(Setting::Colour))
            .expect("the Colour row opens the picker");
        let original = Setting::Colour.current(&rig.m);
        let mut pick = ColourPick::open(anchor, pick::rgb_or_fallback(original), original);
        let card = pick.place(popup_area((1100.0, 2400.0)));
        assert!(card.w > 200.0 && card.h > 200.0, "{card:?}");
        Open { rig, pick }
    }

    /// The point of the picker's square at saturation `s` and brightness `v`, each 0 to 1.
    fn square(&self, s: f32, v: f32) -> (f32, f32) {
        let r = self.pick.layout().square;
        (r.x + s * r.w, r.y + (1.0 - v) * r.h)
    }

    /// A value on its way: the worker's turn, and its read-back taken.
    fn write(&mut self, v: Val, phase: Phase) {
        if let Some(c) = self.rig.act(Setting::Colour, v, phase) {
            self.pick.sent = Some(v);
            self.rig.run(vec![c]);
        }
    }

    /// The window's `about_to_wait`: a value that waited out the throttle goes.
    fn tick(&mut self) {
        let Some(c) = self.rig.desk.tick(&self.rig.m, self.rig.t) else {
            return;
        };
        if let Cmd::Write(w) = &c {
            self.pick.sent = Some(w.val);
        }
        self.rig.run(vec![c]);
    }

    fn press(&mut self, x: f32, y: f32) {
        match self.pick.press(x, y, false, 1) {
            Press::Away => self.close(false),
            Press::Colour(v) => self.write(v, Phase::Drag),
            Press::Taken => {}
        }
    }

    fn drag(&mut self, x: f32, y: f32) {
        if let (_, Some(v)) = self.pick.drag(x, y) {
            self.write(v, Phase::Drag);
        }
    }
    fn release(&mut self) {
        if let Some(v) = self.pick.release() {
            self.write(v, Phase::Release);
        }
    }

    fn key(&mut self, key: KeyName) {
        let (outcome, colour) = self.pick.key(&key, Mods::default(), None);
        if let Some(v) = colour {
            self.write(v, Phase::Drag);
        }
        match outcome {
            ColourOutcome::Accept => self.close(true),
            ColourOutcome::Cancel => self.close(false),
            _ => {}
        }
    }

    /// The window's close: what `pick::on_close` says goes, then a write-back on a cancel.
    fn close(&mut self, accept: bool) {
        let in_hand = self.rig.desk.dragging() == Some(Setting::Colour);
        let write = pick::on_close(
            self.pick.sent,
            self.pick.colour(),
            self.pick.original,
            accept,
            in_hand,
        );
        self.rig.desk.abandon(Setting::Colour, self.rig.t);
        if let Some(v) = write {
            self.write(v, if accept { Phase::Release } else { Phase::Click });
        }
    }
}

/// Arrow keys in the picker send as a drag; Enter then writes the colour as the release, so it is read back and
/// can be undone, even when the last key's value had gone already.
#[test]
fn keys_then_accept_in_the_picker_settle_the_colour() {
    let mut o = Open::new();
    for k in [KeyName::Tab, KeyName::Right, KeyName::Right] {
        o.key(k);
        o.rig.later(200);
        o.tick();
    }
    assert_eq!(o.rig.desk.dragging(), Some(Setting::Colour));
    let before = o.rig.dev.writes.len();
    let colour = o.pick.colour();
    o.key(KeyName::Enter);
    assert!(
        o.rig.dev.writes.len() > before,
        "the accept writes the release"
    );
    assert!(o.rig.desk.dragging().is_none());
    assert!(!o.rig.desk.pending.contains_key(&Setting::Colour));
    assert_eq!(Setting::Colour.current(&o.rig.m), Some(colour));
    assert!(o.rig.desk.undo.is_some());
}

#[test]
fn dragging_in_the_picker_writes_the_colour_throttled_and_the_release_ends_it() {
    let mut o = Open::new();
    let before = o.rig.dev.writes.len();
    let (x, y) = o.square(0.1, 0.9);
    o.press(x, y);
    assert_eq!(o.rig.dev.writes.len(), before + 1, "a press writes at once");
    // A press is the start of a drag: the model takes the colour on release, and the ring follows the pending one
    // in between, as for a slider.
    assert_eq!(
        Setting::Colour.current(&o.rig.desk.shown(&o.rig.m)),
        Some(o.pick.colour())
    );
    // 100 moves 4 ms apart: 400 ms of dragging, as the slider test does.
    for k in 0..100 {
        let t = k as f32 / 100.0;
        let (x, y) = o.square(0.1 + 0.8 * t, 0.9 - 0.7 * t);
        o.drag(x, y);
        o.rig.later(4);
        o.tick();
    }
    let during = o.rig.dev.writes.len() - before;
    assert!((2..=7).contains(&during), "{during} writes in 400 ms");
    let last = o.pick.colour();
    o.release();
    assert_eq!(o.rig.dev.writes.last(), Some(&(Setting::Colour, last)));
    // The read-back is the colour written: the row and the ring follow it, nothing is left pending.
    assert_eq!(o.rig.m.colour, rgb_of(last));
    assert!(o.rig.desk.pending.is_empty());
    assert!(o.rig.desk.dragging().is_none());
    // Undo is one step: the colour from before the whole press, drag and release.
    assert_eq!(
        o.rig.desk.undo,
        Some(Undo {
            setting: Setting::Colour,
            before: rgb_val([255, 0, 0]),
            after: last,
            on: None,
        })
    );
    // Every report sent is the CLI's for `--lighting-rgb R G B`.
    let mut want = Vec::new();
    for (_, v) in &o.rig.dev.writes {
        want.extend(hex_reports(Setting::Colour, *v, &o.rig.m));
    }
    assert_eq!(o.rig.dev.sent.iter().map(hex).collect::<Vec<_>>(), want);
}

#[test]
fn escape_after_a_drag_writes_the_colour_from_before_the_open_back() {
    let mut o = Open::new();
    let red = [255, 0, 0];
    let (x, y) = o.square(0.9, 0.2);
    o.press(x, y);
    o.release();
    let picked = o.rig.m.colour.expect("the drag was read back");
    assert_ne!(picked, red);
    assert_eq!(o.pick.sent, Some(rgb_val(picked)));
    o.key(KeyName::Escape);
    assert_eq!(
        o.rig.dev.writes.last(),
        Some(&(Setting::Colour, rgb_val(red)))
    );
    assert_eq!(o.rig.m.colour, Some(red));
    assert!(o.rig.desk.pending.is_empty());
}

#[test]
fn a_press_away_from_the_picker_closes_it_without_a_write() {
    let mut o = Open::new();
    let (writes, sent) = (o.rig.dev.writes.len(), o.rig.dev.sent.len());
    assert!(o.pick.sent.is_none());
    // The title row: away from the card and from the row that opened it.
    o.press(20.0, 10.0);
    assert_eq!(o.rig.dev.writes.len(), writes);
    assert_eq!(o.rig.dev.sent.len(), sent);
    assert_eq!(o.rig.m.colour, Some([255, 0, 0]));
    assert!(o.rig.desk.pending.is_empty());
}

#[test]
fn the_open_picker_covers_what_is_under_it_and_stays_inside_the_window() {
    let m = Sample::Busy.model();
    let mut fx = Fx::still();
    let closed = draw_page(&m, Page::Lighting, &mut fx);
    let anchor = closed
        .hits
        .rect_of(Hit::Open(Setting::Colour))
        .expect("the Colour row opens the picker");
    let mut pick = ColourPick::open(anchor, [0, 200, 255], None);
    pick.place(popup_area((1100.0, 2400.0)));
    fx.pick = Some(pick);
    let open = draw_page(&m, Page::Lighting, &mut fx);
    let card = open.hits.rect_of(Hit::Blocked).expect("the card is there");
    assert!(card.x >= 0.0 && card.right() <= 1100.0, "{card:?}");
    assert!(card.y >= 36.0 && card.bottom() <= 2400.0, "{card:?}");
    for x in (card.x as i32..card.right() as i32).step_by(11) {
        for y in (card.y as i32..card.bottom() as i32).step_by(11) {
            assert_eq!(
                open.hits.at(x as f32, y as f32),
                Some(Hit::Blocked),
                "{x}, {y}"
            );
        }
    }
    assert_ne!(closed.hits.at(card.cx(), card.cy()), Some(Hit::Blocked));
}

#[test]
fn a_quick_pick_colour_is_the_cli_write_for_lighting_rgb() {
    let m = Sample::Busy.model();
    let out = frame_of(&m, Page::Lighting);
    let green = rgb_val([0, 255, 0]);
    let swatch = out
        .hits
        .rect_of(Hit::Set(Setting::Colour, green))
        .expect("a quick-pick swatch");
    assert_eq!(
        out.hits.at(swatch.cx(), swatch.cy()),
        Some(Hit::Set(Setting::Colour, green))
    );
    let mut rig = Rig::new();
    rig.click(Setting::Colour, green);
    assert_eq!(
        rig.dev.sent.iter().map(hex).collect::<Vec<_>>(),
        hex_reports(Setting::Colour, green, &rig.m)
    );
    // A colour no swatch has is the CLI's own reports too (`--lighting-rgb 12 34 56`).
    rig.click(Setting::Colour, rgb_val([12, 34, 56]));
    assert_eq!(
        rig.dev.sent[9..].iter().map(hex).collect::<Vec<_>>(),
        cli_reports(&["--lighting-rgb", "12", "34", "56"])
    );
    assert_eq!(rig.m.colour, Some([12, 34, 56]));
    assert_eq!(Setting::Colour.text(rgb_val([12, 34, 56])), "#0c2238");
}

#[test]
fn a_sent_write_whose_read_back_failed_stays_pending_and_settles() {
    let mut rig = Rig::new();
    assert_eq!(rig.m.status.sbx_enabled, Some(true));
    // every read of the turn fails, the worker's retries included
    rig.dev.failed_reads = 10;
    rig.click(Setting::Sbx, Val::On(false));
    assert_eq!(rig.dev.writes, [(Setting::Sbx, Val::On(false))]);
    assert_eq!(rig.toast, None, "nothing is said yet");
    assert!(rig.desk.pending.contains_key(&Setting::Sbx));
    // a follow-up read that fails too keeps it waiting
    rig.dev.failed_reads = 1;
    rig.later(1000);
    assert!(rig.follow());
    assert_eq!(rig.toast, None);
    assert!(rig.desk.pending.contains_key(&Setting::Sbx));
    // the next one answers
    rig.dev.failed_reads = 0;
    rig.later(2000);
    assert!(rig.follow());
    assert_eq!(
        rig.toast.as_deref(),
        Some("SBX turned off. Ctrl+Z undoes it.")
    );
    assert!(rig.desk.pending.is_empty());
    assert!(matches!(rig.m.conn, Conn::Connected));
}

#[test]
fn a_sent_write_never_confirmed_is_not_called_unmade() {
    let mut rig = Rig::new();
    rig.dev.failed_reads = usize::MAX;
    rig.click(Setting::Sbx, Val::On(false));
    for gap in [1000, 2000, 4000] {
        rig.later(gap);
        assert!(rig.follow());
        assert_eq!(rig.toast, None);
    }
    rig.later(1000);
    let t = rig.desk.timed_out(&mut rig.m, rig.t).expect("one toast");
    assert!(!t.text.contains("not made"), "{}", t.text);
    assert!(t.text.contains("hasn't confirmed"), "{}", t.text);
}

#[test]
fn a_failed_g6_read_still_takes_the_fresh_mixer() {
    let mut rig = Rig::new();
    rig.dev.read_gone = true;
    let s = Setting::MasterVolume;
    rig.click(s, Val::Int(42));
    assert_eq!(rig.m.mixer, rig.dev.mixer);
    assert_eq!(s.current(&rig.m), Some(Val::Int(42)));
    let mut m = Model::with_status(Sample::Busy.model().status, None);
    m.apply(Err("gone".into()), Some(crate::sample::busy_mixer()));
    assert_eq!(m.mixer, Some(crate::sample::busy_mixer()));
}

#[test]
fn an_eq_edit_between_two_switches_settles_on_the_output_it_was_made_on() {
    let mut rig = Rig::new();
    rig.dev.memory = Some(Default::default());
    rig.dev.status.output = Some("Speakers".into());
    rig.m.status.output = Some("Speakers".into());
    let eq = Setting::Eq.current(&rig.m).expect("the EQ is read");
    let Val::On(on) = eq else { panic!("a switch") };
    // Headphones, the EQ flipped there, then Speakers again: one turn
    let cmds = [
        rig.act(Setting::Output, Val::Int(1), Phase::Click),
        rig.act(Setting::Eq, Val::On(!on), Phase::Click),
        rig.act(Setting::Output, Val::Int(0), Phase::Click),
    ];
    rig.run(cmds.into_iter().flatten().collect());
    let toast = rig.toast.clone().unwrap_or_default();
    assert!(!toast.contains("not"), "{toast}");
    assert!(rig.desk.pending.is_empty(), "{:?}", rig.desk.pending);
    // Speakers has its own EQ back, and Headphones kept the edit
    assert_eq!(Setting::Eq.current(&rig.m), Some(eq));
    let mem = rig.dev.memory.as_ref().unwrap();
    assert_eq!(mem.get("Headphones"), Some(&Val::On(!on)));
}

#[test]
fn writes_after_a_failed_output_switch_are_not_sent_and_the_switch_is_reported() {
    let mut rig = Rig::new();
    rig.dev.status.output = Some("Speakers".into());
    rig.m.status.output = Some("Speakers".into());
    let Some(Val::On(on)) = Setting::Eq.current(&rig.m) else {
        panic!("a switch")
    };
    let cmds = [
        rig.act(Setting::Output, Val::Int(1), Phase::Click),
        rig.act(Setting::Eq, Val::On(!on), Phase::Click),
        rig.act(Setting::Output, Val::Int(0), Phase::Click),
    ];
    // the switch is refused: the EQ meant for Headphones must not go to Speakers
    rig.dev.refuse = true;
    let mut results = Vec::new();
    let mut q = Queue::default();
    for c in cmds.into_iter().flatten() {
        q.add(c);
    }
    serve_parts(&mut rig.dev, q, &mut |r| results.push(r));
    assert_eq!(results.len(), 3);
    for r in &results[1..] {
        assert_eq!(
            r.writes[0].result,
            Err(crate::worker::NOT_SENT_SWITCH.into())
        );
    }
    assert!(rig.dev.writes.is_empty());
    // the switch's failure is said even though a newer output is already waiting
    let first = results.remove(0);
    let t = rig
        .desk
        .reconcile(&mut rig.m, first, rig.t)
        .expect("a toast");
    assert!(t.text.starts_with("Output was not changed"), "{}", t.text);
}

/// A drag abandoned after a write whose read-back already came (and was left for the release) keeps that write
/// pending, and a follow-up read settles it rather than leaving it pending for good.
#[test]
fn an_abandoned_drag_settles_its_last_write() {
    let mut rig = Rig::new();
    let v1 = rgb_val([1, 2, 3]);
    let v2 = rgb_val([4, 5, 6]);
    let c = rig.act(Setting::Colour, v1, Phase::Drag);
    rig.run(c.into_iter().collect());
    assert!(
        rig.act(Setting::Colour, v2, Phase::Drag).is_none(),
        "throttled"
    );
    rig.desk.abandon(Setting::Colour, rig.t);
    assert_eq!(
        rig.desk.pending.get(&Setting::Colour).map(|p| p.val),
        Some(v1)
    );
    for _ in 0..4 {
        rig.later(5000);
        rig.follow();
    }
    assert!(!rig.desk.pending.contains_key(&Setting::Colour), "settled");
    assert_eq!(Setting::Colour.current(&rig.m), Some(v1));
}

#[test]
fn an_unconfirmed_eq_edit_is_not_judged_against_the_output_switched_to() {
    let mut rig = Rig::new();
    rig.dev.status.output = Some("Speakers".into());
    rig.m.status.output = Some("Speakers".into());
    Setting::Eq.put(Val::On(true), &mut rig.m);
    rig.dev.status = rig.m.status.clone();
    let mut mem = std::collections::HashMap::new();
    mem.insert("Headphones".to_string(), Val::On(true));
    rig.dev.memory = Some(mem);
    // EQ Off on Speakers: sent, but the read-backs leave the EQ out
    rig.dev.silent_eq = 1;
    rig.click(Setting::Eq, Val::On(false));
    assert_eq!(rig.desk.pending[&Setting::Eq].on, Some(Output::Speakers));
    assert!(rig.desk.settling.contains_key(&Setting::Eq));
    // then Headphones, whose own EQ is On
    rig.later(100);
    rig.click(Setting::Output, Val::Int(1));
    let toast = rig.toast.clone().unwrap_or_default();
    assert!(!toast.contains("was not set"), "{toast}");
    // the drop is said over the switch's own confirmation
    assert!(
        toast.contains("couldn't be confirmed before the output switch"),
        "{toast}"
    );
    assert!(rig.desk.pending.is_empty(), "{:?}", rig.desk.pending);
    assert!(rig.desk.settling.is_empty());
    assert_ne!(rig.desk.undo.map(|u| u.setting), Some(Setting::Eq));
    // the drop alone, with the read showing Headphones, is said neutrally
    let mut d = Desk::default();
    let mut m = rig.m.clone();
    m.status.output = Some("Speakers".into());
    d.intent(&m, Setting::Eq, Val::On(false), Phase::Click, rig.t)
        .unwrap();
    // its write went out on Speakers
    d.pending.get_mut(&Setting::Eq).unwrap().out = true;
    let r = ReadResult {
        user: false,
        status: Ok(rig.dev.status.clone()),
        mixer: None,
        mixer_why: None,
        notice: None,
        writes: Vec::new(),
        effect_ended: None,
        more: false,
        mute_notice: None,
        outside: None,
        outside_mdmix: false,
        accepted_output: None,
        switch_attempted: None,
        presence: None,
    };
    let t = d.reconcile(&mut m, r, rig.t).expect("a toast");
    assert!(
        t.text
            .contains("couldn't be confirmed before the output switch"),
        "{}",
        t.text
    );
    assert!(d.pending.is_empty());
}

fn plain_read(status: DeviceStatus, writes: Vec<WriteOutcome>) -> ReadResult {
    ReadResult {
        user: false,
        status: Ok(status),
        mixer: None,
        mixer_why: None,
        notice: None,
        writes,
        effect_ended: None,
        more: false,
        mute_notice: None,
        outside: None,
        outside_mdmix: false,
        accepted_output: None,
        switch_attempted: None,
        presence: None,
    }
}

#[test]
fn a_value_waiting_for_its_switch_is_not_dropped_by_a_read_from_before_it() {
    let mut rig = Rig::new();
    rig.dev.status.output = Some("Speakers".into());
    rig.m.status.output = Some("Speakers".into());
    let cmds = [
        rig.act(Setting::Output, Val::Int(1), Phase::Click),
        rig.act(Setting::Eq, Val::On(false), Phase::Click),
    ];
    assert_eq!(rig.desk.pending[&Setting::Eq].on, Some(Output::Headphones));
    // a read made before the switch went out still shows Speakers: the EQ is still on its way
    let early = plain_read(rig.dev.status.clone(), Vec::new());
    let t = rig.desk.reconcile(&mut rig.m, early, rig.t);
    assert!(rig.desk.pending.contains_key(&Setting::Eq), "{t:?}");
    // the switch fails: its part alone comes back, and what waited for it goes with it
    rig.dev.refuse = true;
    let mut q = Queue::default();
    for c in cmds.into_iter().flatten() {
        q.add(c);
    }
    let mut results = Vec::new();
    serve_parts(&mut rig.dev, q, &mut |r| results.push(r));
    rig.desk.reconcile(&mut rig.m, results.remove(0), rig.t);
    // the EQ was never sent: it waits for its own outcome, which says it was refused
    assert!(rig.desk.pending.contains_key(&Setting::Eq));
    let t = rig.desk.reconcile(&mut rig.m, results.remove(0), rig.t);
    let t = t.map(|t| t.text).unwrap_or_default();
    assert!(t.starts_with("Equalizer was not changed"), "{t}");
    assert!(!rig.desk.pending.contains_key(&Setting::Eq));
}

#[test]
fn the_eq_preset_and_sbx_profile_are_kept_per_output() {
    let mut m = Sample::Busy.model();
    m.status.output = Some("Speakers".into());
    let d = Desk::default();
    for s in [Setting::EqPreset, Setting::SbxProfile, Setting::Eq] {
        assert_eq!(d.sent_on(&m, s), Some(Output::Speakers), "{s:?}");
    }
    assert_eq!(d.sent_on(&m, Setting::MicBoost), None);
}

#[test]
fn a_waiting_eq_drag_value_goes_before_an_output_switch() {
    let mut rig = Rig::new();
    rig.dev.status.output = Some("Speakers".into());
    rig.m.status.output = Some("Speakers".into());
    let s = Setting::EqBand(3);
    let mut cmds: Vec<Cmd> = rig.act(s, Val::Int(10), Phase::Drag).into_iter().collect();
    assert!(rig.act(s, Val::Int(20), Phase::Drag).is_none());
    // the switch is clicked while 20 still waits for the throttle: it goes first
    let first = rig.desk.before_switch(&rig.m, rig.t);
    assert!(matches!(
        first,
        Some(Cmd::Write(Write {
            val: Val::Int(20),
            ..
        }))
    ));
    cmds.extend(first);
    cmds.extend(rig.act(Setting::Output, Val::Int(1), Phase::Click));
    // nothing is left to flush after the switch
    assert!(
        rig.desk
            .tick(&rig.m, rig.t + Duration::from_secs(1))
            .is_none()
    );
    rig.run(cmds);
    let at = |x: Setting| rig.dev.writes.iter().rposition(|(w, _)| *w == x);
    assert!(at(s) < at(Setting::Output), "{:?}", rig.dev.writes);
    assert_eq!(rig.dev.writes[at(s).unwrap()].1, Val::Int(20));
    let toast = rig.toast.clone().unwrap_or_default();
    assert!(!toast.contains("couldn't be confirmed"), "{toast}");
    assert!(rig.desk.pending.is_empty(), "{:?}", rig.desk.pending);
}

#[test]
fn an_eq_edit_meant_for_a_switch_that_did_not_take_is_refused_in_a_later_turn() {
    let mut rig = Rig::new();
    rig.dev.status.output = Some("Speakers".into());
    rig.m.status.output = Some("Speakers".into());
    // the G6 takes nothing: the switch goes out but it stays on Speakers
    rig.dev.stubborn = true;
    let switch = rig.act(Setting::Output, Val::Int(1), Phase::Click);
    // the EQ is clicked while the switch's turn still runs: it is meant for Headphones
    let Some(Val::On(on)) = Setting::Eq.current(&rig.m) else {
        panic!("a switch")
    };
    let eq = rig.act(Setting::Eq, Val::On(!on), Phase::Click);
    rig.run(switch.into_iter().collect());
    rig.run(eq.into_iter().collect());
    assert!(
        !rig.dev.writes.iter().any(|(s, _)| *s == Setting::Eq),
        "{:?}",
        rig.dev.writes
    );
    let toast = rig.toast.clone().unwrap_or_default();
    assert_eq!(
        toast,
        "Equalizer was not changed: not sent: the G6 reports Speakers"
    );
    assert!(rig.desk.pending.is_empty(), "{:?}", rig.desk.pending);
}

#[test]
fn an_eq_edit_between_two_queued_switches_survives_a_read_from_before_them() {
    let mut rig = Rig::new();
    rig.dev.memory = Some(Default::default());
    rig.dev.status.output = Some("Speakers".into());
    rig.m.status.output = Some("Speakers".into());
    let Some(Val::On(on)) = Setting::Eq.current(&rig.m) else {
        panic!("a switch")
    };
    let cmds = [
        rig.act(Setting::Output, Val::Int(1), Phase::Click),
        rig.act(Setting::Eq, Val::On(!on), Phase::Click),
        rig.act(Setting::Output, Val::Int(0), Phase::Click),
    ];
    assert_eq!(rig.desk.pending[&Setting::Eq].on, Some(Output::Headphones));
    // a read from before any of it shows Speakers, where the last switch goes: the EQ is not yet sent, so it stays
    let early = plain_read(rig.dev.status.clone(), Vec::new());
    rig.desk.reconcile(&mut rig.m, early, rig.t);
    assert!(rig.desk.pending.contains_key(&Setting::Eq));
    rig.run(cmds.into_iter().flatten().collect());
    let toast = rig.toast.clone().unwrap_or_default();
    assert!(
        !toast.contains("not") && !toast.contains("couldn't"),
        "{toast}"
    );
    assert!(rig.desk.pending.is_empty(), "{:?}", rig.desk.pending);
    let mem = rig.dev.memory.as_ref().unwrap();
    assert_eq!(mem.get("Headphones"), Some(&Val::On(!on)));
}

/// A clock source fix the worker made on its own and that failed is said; another write's failure is said first,
/// with the clock's after it, so neither hides the other.
#[test]
fn a_failed_heal_is_said_and_a_follow_up_does_not_hide_another_failure() {
    let mut rig = Rig::new();
    let r = ReadResult {
        user: false,
        status: Ok(rig.dev.status.clone()),
        mixer: rig.dev.mixer.clone(),
        mixer_why: None,
        notice: Some(
            "The clock source is 'DSP Clock' with Direct mode on, and it could not be set.".into(),
        ),
        writes: Vec::new(),
        effect_ended: None,
        more: false,
        mute_notice: None,
        outside: None,
        outside_mdmix: false,
        accepted_output: None,
        switch_attempted: None,
        presence: None,
    };
    let t = rig.desk.reconcile(&mut rig.m, r, rig.t).expect("a toast");
    assert!(
        t.text.starts_with("The clock source is 'DSP Clock'"),
        "{}",
        t.text
    );
    let joined = super::join_toasts(
        Some(Toast::plain("EQ was not changed: busy.")),
        Some(Toast::plain(
            "Direct mode was turned on on the G6, but the clock source was not set.",
        )),
    )
    .unwrap();
    assert_eq!(
        joined.text,
        "EQ was not changed: busy. Direct mode was turned on on the G6, but the clock source was not set."
    );
    assert_eq!(
        super::join_toasts(None, Some(Toast::plain("x")))
            .unwrap()
            .text,
        "x"
    );
}

/// An unconfirmed Direct mode change asks for a read of its own, so the worker's heal can set the clock source.
#[test]
fn an_unconfirmed_direct_mode_asks_for_a_read_of_its_own() {
    let mut rig = Rig::new();
    let r = ReadResult {
        user: false,
        status: Ok(rig.dev.status.clone()),
        mixer: rig.dev.mixer.clone(),
        mixer_why: None,
        notice: None,
        writes: vec![WriteOutcome {
            setting: Setting::DirectMode,
            val: Val::On(true),
            result: Ok(()),
            follow_up: Some(
                "Direct mode on was sent to the G6, but it could not be confirmed.".into(),
            ),
            recheck: true,
        }],
        effect_ended: None,
        more: false,
        mute_notice: None,
        outside: None,
        outside_mdmix: false,
        accepted_output: None,
        switch_attempted: None,
        presence: None,
    };
    rig.desk.reconcile(&mut rig.m, r, rig.t);
    let due = rig.desk.settle_due().expect("a read is due");
    assert!(rig.desk.follow_up(rig.t).is_none(), "not before its time");
    assert!(matches!(
        rig.desk.follow_up(due),
        Some(Cmd::Read { user: false })
    ));
}

/// The G6 switched its output by itself: the watch's read of it, as the worker hands it over.
fn jack_read(rig: &mut Rig, to: Output) -> ReadResult {
    rig.dev.status.output = Some(to.name().into());
    ReadResult {
        outside: Some(to),
        ..plain_read(rig.dev.status.clone(), Vec::new())
    }
}

/// A rig on Speakers.
fn on_speakers() -> Rig {
    let mut rig = Rig::new();
    for s in [&mut rig.dev.status, &mut rig.m.status] {
        s.output = Some("Speakers".into());
    }
    rig
}

#[test]
fn a_switch_outside_the_window_shows_and_is_said_once() {
    let mut rig = on_speakers();
    let r = jack_read(&mut rig, Output::Headphones);
    let t = rig.desk.reconcile(&mut rig.m, r, rig.t).expect("a toast");
    assert_eq!(t.text, "The G6 switched to Headphones.");
    assert_eq!(rig.m.status.output.as_deref(), Some("Headphones"));
    // the window shows it already (a read the user asked for found it first): nothing more to say
    let r = jack_read(&mut rig, Output::Headphones);
    assert_eq!(rig.desk.reconcile(&mut rig.m, r, rig.t), None);
    // over the plain word of a read the user asked for
    let mut r = jack_read(&mut rig, Output::Speakers);
    r.user = true;
    let t = rig.desk.reconcile(&mut rig.m, r, rig.t).expect("a toast");
    assert_eq!(t.text, "The G6 switched to Speakers.");
    // a G6 that comes back on another output was not switched while the window watched
    rig.m.conn = Conn::Away("gone".into());
    let r = jack_read(&mut rig, Output::Headphones);
    assert_eq!(rig.desk.reconcile(&mut rig.m, r, rig.t), None);
}

#[test]
fn our_switch_still_waiting_for_its_answer_is_not_called_the_g6_s() {
    let mut rig = on_speakers();
    rig.dev.silent_output = usize::MAX;
    rig.click(Setting::Output, Val::Int(1));
    assert!(rig.desk.pending.contains_key(&Setting::Output));
    let r = jack_read(&mut rig, Output::Headphones);
    let t = rig.desk.reconcile(&mut rig.m, r, rig.t).expect("a toast");
    assert_eq!(t.text, "Output set to Headphones.");
    assert!(rig.desk.pending.is_empty());
}

#[test]
fn a_slider_of_the_output_left_is_let_go_without_a_write() {
    let mut rig = on_speakers();
    let s = Setting::EqPreamp;
    let first = rig.act(s, Val::Int(20), Phase::Drag).expect("a write");
    rig.run(vec![first]);
    rig.later(10);
    assert!(rig.act(s, Val::Int(30), Phase::Drag).is_none(), "throttled");
    assert!(rig.desk.due().is_some());
    let sent = rig.dev.writes.len();
    // Headphones have another preamp: the drag isn't judged by it
    rig.dev.status.eq_preamp_db = Some(0.0);
    let r = jack_read(&mut rig, Output::Headphones);
    let t = rig.desk.reconcile(&mut rig.m, r, rig.t).expect("a toast");
    assert_eq!(t.text, "The G6 switched to Headphones.");
    assert_eq!(rig.desk.dragging(), None);
    assert!(rig.desk.pending.is_empty(), "{:?}", rig.desk.pending);
    rig.later(1000);
    assert!(rig.desk.tick(&rig.m, rig.t).is_none());
    assert_eq!(rig.dev.writes.len(), sent);

    // a value left to flush goes too
    let mut rig = on_speakers();
    let first = rig.act(s, Val::Int(20), Phase::Drag).expect("a write");
    rig.run(vec![first]);
    rig.later(10);
    rig.act(s, Val::Int(30), Phase::Drag);
    rig.act(Setting::MicBoost, Val::Int(1), Phase::Click);
    assert!(rig.desk.flush.is_some());
    rig.dev.status.eq_preamp_db = Some(0.0);
    let r = jack_read(&mut rig, Output::Headphones);
    let t = rig.desk.reconcile(&mut rig.m, r, rig.t).expect("a toast");
    assert_eq!(t.text, "The G6 switched to Headphones.");
    assert!(rig.desk.flush.is_none());
    assert!(!rig.desk.pending.contains_key(&s));

    // a slider of no output stays in the hand
    let mut rig = on_speakers();
    rig.act(Setting::MasterVolume, Val::Int(20), Phase::Drag);
    let r = jack_read(&mut rig, Output::Headphones);
    rig.desk.reconcile(&mut rig.m, r, rig.t);
    assert_eq!(rig.desk.dragging(), Some(Setting::MasterVolume));
    assert!(rig.desk.pending.contains_key(&Setting::MasterVolume));
}

#[test]
fn a_write_meant_for_the_output_left_is_refused_once_the_switch_was_seen() {
    let mut rig = on_speakers();
    rig.run(vec![Cmd::Read { user: false }]);
    let was = Setting::Eq.current(&rig.m) == Some(Val::On(true));
    // clicked while the window still showed Speakers; the worker sees the switch first
    let c = rig
        .act(Setting::Eq, Val::On(!was), Phase::Click)
        .expect("a write");
    rig.dev.status.output = Some("Headphones".into());
    rig.known.seen = Some(Output::Headphones);
    rig.run(vec![c]);
    assert!(rig.dev.writes.is_empty());
    assert!(rig.toast.as_ref().is_some_and(|t| t.contains("not sent")));
}

#[test]
fn undo_does_not_write_the_old_output_s_value_to_the_new_one() {
    // the G6 was away in between, or wasn't
    for (s, kept, away) in [
        (Setting::Eq, false, false),
        (Setting::Eq, false, true),
        (Setting::EffectLevel(4), false, false),
        (Setting::Aec, true, false),
        (Setting::Aec, true, true),
    ] {
        let mut rig = on_speakers();
        let change = match s.current(&rig.m) {
            Some(Val::Int(v)) => Val::Int(if v == 70 { 20 } else { 70 }),
            value => Val::On(value != Some(Val::On(true))),
        };
        rig.click(s, change);
        assert!(rig.desk.undo.is_some(), "{s:?}");
        if away {
            rig.dev.gone = true;
            rig.run(vec![Cmd::Read { user: false }]);
            assert!(matches!(rig.m.conn, Conn::Away(_)));
        }
        let r = jack_read(&mut rig, Output::Headphones);
        rig.desk.reconcile(&mut rig.m, r, rig.t);
        assert_eq!(rig.desk.undo.is_some(), kept, "{s:?}");
    }
}

#[test]
fn pending_switch_keeps_undo_on_its_original_output_until_the_switch_is_known() {
    let mut rig = on_speakers();
    let surround = Setting::EffectLevel(0);
    surround.put(Val::Int(20), &mut rig.m);
    rig.dev.status.sbx = rig.m.status.sbx;
    rig.click(surround, Val::Int(70));
    let step = rig.desk.undo.expect("confirmed Surround");
    assert_eq!(step.on, Some(Output::Speakers));
    assert!(
        rig.act(Setting::Output, Val::Int(1), Phase::Click)
            .is_some()
    );
    assert!(rig.desk.undo(&rig.m, rig.t).is_err());
    assert_eq!(rig.desk.undo, Some(step));
}

#[test]
fn undo_after_a_switch_uses_the_new_outputs_value_before_the_edit() {
    for answered in [true, false] {
        let mut rig = on_speakers();
        let band = Setting::EqBand(0);
        band.put(Val::Int(0), &mut rig.m);
        assert!(
            rig.act(Setting::Output, Val::Int(1), Phase::Click)
                .is_some()
        );
        let edit = Val::Int(if answered { 0 } else { 20 });
        let same_as_old_output = rig.act(band, edit, Phase::Click).unwrap();
        assert!(matches!(same_as_old_output, Cmd::Write(w) if w.on == Some(Output::Headphones)));
        let mut incoming = rig.m.clone();
        incoming.status.output = Some("Headphones".into());
        if answered {
            band.put(Val::Int(50), &mut incoming);
        } else {
            incoming.status.eq_bands_db = None;
        }
        let answer = |s, v| WriteOutcome {
            setting: s,
            val: v,
            result: Ok(()),
            follow_up: None,
            recheck: false,
        };
        rig.desk.reconcile(
            &mut rig.m,
            plain_read(
                incoming.status.clone(),
                vec![answer(Setting::Output, Val::Int(1))],
            ),
            rig.t,
        );
        band.put(edit, &mut incoming);
        rig.desk.reconcile(
            &mut rig.m,
            plain_read(incoming.status, vec![answer(band, edit)]),
            rig.t,
        );
        if answered {
            let undo = rig.desk.undo(&rig.m, rig.t).unwrap().unwrap();
            assert!(
                matches!(undo, Cmd::Write(w) if w.val == Val::Int(50) && w.on == Some(Output::Headphones))
            );
        } else {
            assert!(rig.desk.undo.is_none());
        }
    }
}

#[test]
fn an_edit_after_switching_cannot_undo_to_an_unanswered_outputs_band() {
    let mut rig = on_speakers();
    let band = Setting::EqBand(0);
    band.put(Val::Int(0), &mut rig.m);
    let mut incoming = rig.m.status.clone();
    incoming.output = Some("Headphones".into());
    incoming.eq_bands_db = None;
    rig.desk
        .reconcile(&mut rig.m, plain_read(incoming.clone(), vec![]), rig.t);
    assert_eq!(band.current(&rig.m), Some(Val::Int(0)));
    let edit = Val::Int(20);
    assert!(rig.act(band, edit, Phase::Click).is_some());
    let mut bands = [None; 10];
    bands[0] = Some(2.0);
    incoming.eq_bands_db = Some(bands);
    let toast = rig
        .desk
        .reconcile(
            &mut rig.m,
            plain_read(
                incoming,
                vec![WriteOutcome {
                    setting: band,
                    val: edit,
                    result: Ok(()),
                    follow_up: None,
                    recheck: false,
                }],
            ),
            rig.t,
        )
        .unwrap();
    assert!(rig.desk.undo.is_none());
    assert!(!toast.text.contains("Ctrl+Z"));
}

#[test]
fn confirmed_edits_still_offer_undo_after_a_profile_and_in_direct_mode() {
    let mut rig = Rig::new();
    let band = Setting::EqBand(0);
    let writes = rig
        .desk
        .load_profile(&rig.m, "EQ", &[(band, Val::Int(30))])
        .unwrap();
    rig.run(writes);
    for (before, after) in [(30, 40), (40, 50)] {
        rig.click(band, Val::Int(after));
        assert_eq!(rig.desk.undo.unwrap().before, Val::Int(before));
        assert!(rig.toast.as_ref().unwrap().contains("Ctrl+Z"));
    }
    rig.click(Setting::DirectMode, Val::On(true));
    assert!(rig.m.direct());
    let volume = Setting::MasterVolume;
    let before = volume.current(&rig.m).unwrap();
    rig.click(volume, Val::Int(48));
    assert_eq!(rig.desk.undo.unwrap().before, before);
    assert!(rig.toast.as_ref().unwrap().contains("Ctrl+Z"));
    // The mixer accepted the request, but rounded it back to the same level.
    rig.dev.quantize = Some(Val::Int(48));
    rig.click(volume, Val::Int(49));
    assert!(rig.desk.undo.is_none());
    assert!(!rig.toast.as_ref().unwrap().contains("Ctrl+Z"));
}

#[test]
fn a_new_pending_edit_copies_the_previous_value_only_on_the_same_output() {
    let mut rig = on_speakers();
    let band = Setting::EqBand(0);
    band.put(Val::Int(0), &mut rig.m);
    assert!(rig.act(band, Val::Int(40), Phase::Click).is_some());
    band.put(Val::Int(10), &mut rig.m);
    assert!(rig.act(band, Val::Int(30), Phase::Click).is_some());
    assert_eq!(rig.desk.pending[&band].before, Some(Val::Int(0)));
    assert!(
        rig.act(Setting::Output, Val::Int(1), Phase::Click)
            .is_some()
    );
    assert!(rig.act(band, Val::Int(20), Phase::Click).is_some());
    assert_eq!(rig.desk.pending[&band].on, Some(Output::Headphones));
    assert_eq!(rig.desk.pending[&band].before, Some(Val::Int(10)));
}

#[test]
fn a_profile_for_the_pending_output_does_not_skip_a_value_from_the_old_one() {
    let mut rig = on_speakers();
    let band = Setting::EqBand(0);
    let value = Val::Int(10);
    band.put(value, &mut rig.m);
    rig.m.heard = rig.m.status.clone();
    assert!(
        rig.act(Setting::Output, Val::Int(1), Phase::Click)
            .is_some()
    );
    let writes = rig
        .desk
        .load_profile(&rig.m, "Studio", &[(band, value)])
        .unwrap();
    assert!(
        matches!(writes.as_slice(), [Cmd::Write(w)] if w.setting == band && w.on == Some(Output::Headphones))
    );
}

#[test]
fn smart_mode_and_endpoint_defaults_offer_no_undo() {
    for s in [
        Setting::SmartMode,
        Setting::DefaultDevice(0),
        Setting::DefaultComm(0),
    ] {
        let mut desk = Desk::default();
        let before = if s == Setting::SmartMode {
            Val::Int(2)
        } else {
            Val::On(false)
        };
        let after = if s == Setting::SmartMode {
            Val::Int(0)
        } else {
            Val::On(true)
        };
        let toast = desk.confirmed_toast(
            s,
            Pending {
                val: after,
                before: Some(before),
                undo: false,
                displaced: false,
                on: None,
                out: true,
                batch: false,
            },
            after,
            false,
        );
        assert!(desk.undo.is_none(), "{s:?}");
        assert!(!toast.text.contains("Ctrl+Z"));
    }
}

/// The G6 keeps the SBX levels per output too (its dumps in `doc/protocol.md`, "Output").
#[test]
fn an_sbx_level_belongs_to_the_output_it_was_set_on() {
    let mut rig = on_speakers();
    let s = Setting::EffectLevel(0);
    let c = rig.act(s, Val::Int(70), Phase::Click).expect("a write");
    assert!(matches!(&c, Cmd::Write(w) if w.on == Some(Output::Speakers)));
    rig.dev.status.output = Some("Headphones".into());
    rig.known.seen = Some(Output::Headphones);
    rig.run(vec![c]);
    assert!(rig.dev.writes.is_empty());
}

#[test]
fn smart_mode_belongs_to_the_output_whose_level_it_can_change() {
    let mut rig = on_speakers();
    let s = Setting::SmartMode;
    let c = rig.act(s, Val::Int(2), Phase::Click).expect("a write");
    assert!(matches!(&c, Cmd::Write(w) if w.on == Some(Output::Speakers)));
    rig.dev.status.output = Some("Headphones".into());
    rig.known.seen = Some(Output::Headphones);
    rig.run(vec![c]);
    assert!(rig.dev.writes.is_empty());
}

/// A drag begun for the output of a switch on its way is not the old output's: the G6 being found there keeps it.
#[test]
fn a_slider_meant_for_the_new_output_stays_in_the_hand() {
    let mut rig = on_speakers();
    rig.dev.silent_output = usize::MAX;
    rig.click(Setting::Output, Val::Int(1));
    assert_eq!(rig.desk.output_meant(&rig.m), Some(Output::Headphones));
    rig.act(Setting::EqPreamp, Val::Int(20), Phase::Drag);
    rig.later(10);
    rig.act(Setting::EqPreamp, Val::Int(30), Phase::Drag);
    let r = jack_read(&mut rig, Output::Headphones);
    rig.desk.reconcile(&mut rig.m, r, rig.t);
    assert_eq!(rig.desk.dragging(), Some(Setting::EqPreamp));
    assert_eq!(
        rig.desk.pending.get(&Setting::EqPreamp).map(|p| p.val),
        Some(Val::Int(30))
    );
    assert!(rig.desk.due().is_some(), "its waiting value still goes");
}

/// The worker refused a write because the G6 is on the other output: that output is shown, not doubted.
#[test]
fn an_output_the_worker_settled_on_is_not_doubted() {
    let mut rig = on_speakers();
    let was = Setting::Eq.current(&rig.m) == Some(Val::On(true));
    rig.act(Setting::Eq, Val::On(!was), Phase::Click);
    let r = ReadResult {
        writes: vec![WriteOutcome {
            setting: Setting::Eq,
            val: Val::On(!was),
            result: Err("not sent: the G6 reports Headphones".into()),
            follow_up: None,
            recheck: false,
        }],
        ..jack_read(&mut rig, Output::Headphones)
    };
    rig.desk.reconcile(&mut rig.m, r, rig.t);
    assert_eq!(rig.m.status.output.as_deref(), Some("Headphones"));
    assert!(rig.desk.output_check.is_none());
}

/// #31, through the worker and the desk: the headphones are unplugged while a slider of theirs is dragged, so a moment
/// after its last write. The next one is refused, and the window shows the output the G6 is on at once.
#[test]
fn an_unplug_during_a_drag_shows_at_once() {
    let mut rig = on_speakers();
    rig.run(vec![Cmd::Read { user: false }]);
    let s = Setting::EqPreamp;
    let c = rig.act(s, Val::Int(20), Phase::Drag).expect("a write");
    rig.run(vec![c]);
    // the write was a moment ago, however slow the machine
    rig.known.sent(Instant::now() + Duration::from_secs(60));
    rig.dev.status.output = Some("Headphones".into());
    rig.dev.status.eq_preamp_db = Some(-5.0);
    let sent = rig.dev.writes.len();
    rig.later(100);
    let c = rig.act(s, Val::Int(30), Phase::Drag).expect("a write");
    rig.run(vec![c]);
    assert_eq!(rig.dev.writes.len(), sent, "refused");
    assert_eq!(rig.m.status.output.as_deref(), Some("Headphones"));
    assert_eq!(rig.m.status.eq_preamp_db, Some(-5.0));
    assert_eq!(rig.desk.dragging(), None);
    assert!(rig.desk.pending.is_empty());
    assert!(rig.desk.output_check.is_none());
    assert_eq!(rig.toast.as_deref(), Some("The G6 switched to Headphones."));
}

/// A write that was never sent leaves nothing settling, so the read after it is believed; one that was sent does.
#[test]
fn a_refused_write_casts_no_doubt_on_the_output() {
    for (result, doubted) in [
        (
            Err("not sent: the G6 reports Headphones".to_string()),
            false,
        ),
        (Err("The G6 did not take the write: x".to_string()), true),
        (Ok(()), true),
    ] {
        let mut rig = on_speakers();
        rig.dev.status.output = Some("Headphones".into());
        let w = WriteOutcome {
            setting: Setting::MicBoost,
            val: Val::Int(1),
            result: result.clone(),
            follow_up: None,
            recheck: false,
        };
        let r = plain_read(rig.dev.status.clone(), vec![w]);
        rig.desk.reconcile(&mut rig.m, r, rig.t);
        assert_eq!(rig.desk.output_check.is_some(), doubted, "{result:?}");
        let shown = if doubted { "Speakers" } else { "Headphones" };
        assert_eq!(rig.m.status.output.as_deref(), Some(shown), "{result:?}");
    }
}

/// With the output in doubt, the read's EQ may be the other output's: it neither shows nor answers what was asked.
#[test]
fn a_doubted_output_s_values_answer_nothing() {
    let mut rig = on_speakers();
    let s = Setting::EqPreamp;
    let c = rig.act(s, Val::Int(20), Phase::Click).expect("a write");
    // the write went out, and the read after it is of the other output
    let mut other = rig.dev.status.clone();
    other.output = Some("Headphones".into());
    other.eq_preamp_db = Some(-5.0);
    let Cmd::Write(w) = c else { unreachable!() };
    let w = WriteOutcome {
        setting: w.setting,
        val: w.val,
        result: Ok(()),
        follow_up: None,
        recheck: false,
    };
    let t = rig
        .desk
        .reconcile(&mut rig.m, plain_read(other, vec![w]), rig.t);
    assert_eq!(t, None, "no false word of it");
    assert_eq!(s.current(&rig.desk.shown(&rig.m)), Some(Val::Int(20)));
    assert_ne!(rig.m.status.eq_preamp_db, Some(-5.0));
    // the read that settles it has the output and its value
    rig.dev.status.eq_preamp_db = Some(2.0);
    let r = plain_read(rig.dev.status.clone(), Vec::new());
    let t = rig.desk.reconcile(&mut rig.m, r, rig.t).expect("a toast");
    assert!(t.text.starts_with("EQ preamp set to"), "{}", t.text);
}

/// A slider dragged for the output of a switch that then fails, or is never confirmed, is let go: it was meant for an
/// output the G6 isn't on.
#[test]
fn a_slider_for_a_switch_that_did_not_come_is_let_go() {
    for fails in [true, false] {
        let mut rig = on_speakers();
        let out = rig
            .act(Setting::Output, Val::Int(1), Phase::Click)
            .expect("a write");
        let s = Setting::EqPreamp;
        if fails {
            let c = rig.act(s, Val::Int(20), Phase::Drag).expect("a write");
            rig.later(10);
            assert!(rig.act(s, Val::Int(30), Phase::Drag).is_none());
            rig.dev.refuse = true;
            rig.run(vec![out, c]);
        } else {
            rig.dev.silent_output = usize::MAX;
            rig.run(vec![out]);
            rig.act(s, Val::Int(20), Phase::Drag).expect("a write");
            rig.later(10);
            assert!(rig.act(s, Val::Int(30), Phase::Drag).is_none());
            assert_eq!(rig.desk.dragging(), Some(s));
            rig.later(9000);
            assert!(rig.desk.timed_out(&mut rig.m, rig.t).is_some());
        }
        assert_eq!(rig.desk.output_meant(&rig.m), Some(Output::Speakers));
        assert_eq!(rig.desk.dragging(), None, "fails {fails}");
        assert!(!rig.desk.pending.contains_key(&s), "fails {fails}");
        rig.later(1000);
        assert!(rig.desk.tick(&rig.m, rig.t).is_none(), "nothing is sent");
    }
}
