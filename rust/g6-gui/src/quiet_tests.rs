//! Tests of `quiet`, through the worker's turns and its loop.

use super::*;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};

use g6_proto::plan::Action;
use g6_proto::status::DeviceStatus;
use g6_proto::wire::HidReport;

use crate::desk::Desk;
use crate::intent::{OsWrite, Setting, Target, Val};
use crate::model::{MixerView, Model};
use crate::watch::Known;
use crate::worker::{Cmd, Peak, Queue, ReadResult, Write, run, serve_parts_seen};

use Output::{Headphones, Speakers};

/// The fake G6 and its playback endpoint.
struct G6 {
    output: Output,
    muted: bool,
    /// The person wants switches muted.
    wanted: bool,
    /// What was done, in order.
    log: Vec<String>,
    /// The mute can't be read.
    unreadable: bool,
    /// This many mutes, and unmutes, fail (and change nothing).
    mute_fails: usize,
    unmute_fails: usize,
    /// An unmute is made but says it failed.
    unmute_lies: bool,
    /// The person's own mute write fails.
    person_fails: bool,
    send_fails: bool,
    /// The G6 takes the switch and stays where it was.
    stubborn: bool,
    /// Neither the output query nor a read is answered.
    silent: bool,
    /// Unplugged.
    gone: bool,
    leaving: bool,
    /// What happens at the first output query: the G6 goes, the window closes, a person's command, a panic.
    at_query: Option<Event>,
}

enum Event {
    Unplug,
    Close,
    Ask(Sender<Cmd>, Cmd),
    Panic,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<G6>>);

impl Fake {
    fn new() -> Fake {
        Fake(Arc::new(Mutex::new(G6 {
            output: Speakers,
            muted: false,
            wanted: true,
            log: Vec::new(),
            unreadable: false,
            mute_fails: 0,
            unmute_fails: 0,
            unmute_lies: false,
            person_fails: false,
            send_fails: false,
            stubborn: false,
            silent: false,
            gone: false,
            leaving: false,
            at_query: None,
        })))
    }
    fn g6(&self) -> MutexGuard<'_, G6> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The log without what a turn does anyway, and repeats as one.
    fn told(&self) -> Vec<String> {
        let mut l: Vec<String> = self
            .g6()
            .log
            .iter()
            .filter(|s| *s != "read")
            .cloned()
            .collect();
        l.dedup();
        l
    }
    /// One turn of the worker.
    fn turn(&self, cmds: Vec<Cmd>) -> Vec<ReadResult> {
        self.turn_knowing(&mut Known::default(), cmds)
    }
    fn turn_knowing(&self, known: &mut Known, cmds: Vec<Cmd>) -> Vec<ReadResult> {
        let mut q = Queue::default();
        for c in cmds {
            q.add(c);
        }
        let mut out = Vec::new();
        serve_parts_seen(&mut self.clone(), q, known, &mut |r| out.push(r));
        out
    }
}

impl Device for Fake {
    fn send(&mut self, w: &Write, _r: &[HidReport]) -> Result<(), String> {
        let mut g = self.g6();
        if g.gone || g.send_fails {
            g.log.push("send failed".into());
            return Err("the write failed".into());
        }
        if let Target::Hid(Action::SetOutput(o)) = &w.target {
            g.log.push(format!("to {}", o.name()));
            if !g.stubborn {
                g.output = *o;
            }
        } else {
            let muted = if g.muted { " muted" } else { "" };
            g.log.push(format!("{:?}{muted}", w.setting));
        }
        Ok(())
    }
    fn os_write(&mut self, w: &Write, os: &OsWrite) -> Result<(), String> {
        let mut g = self.g6();
        if g.person_fails {
            return Err("refused".into());
        }
        if let (Setting::MasterMute, OsWrite::EndpointMute { muted, .. }) = (w.setting, os) {
            g.muted = *muted;
            g.log.push(format!("person: {muted}"));
        }
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        let mut g = self.g6();
        g.log.push("read".into());
        if g.gone {
            return Err("No G6 could be found.".into());
        }
        if g.silent {
            return Err("The G6 was found but did not answer.".into());
        }
        let mut s = crate::sample::live_status();
        s.output = Some(g.output.name().into());
        Ok(s)
    }
    fn mixer(&mut self) -> Option<MixerView> {
        let g = self.g6();
        let mut v = crate::sample::busy_mixer();
        v.master.muted = Some(g.muted);
        (!g.gone).then_some(v)
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        Ok(())
    }
    fn end_frames(&mut self) {}
    fn present(&mut self) -> Option<bool> {
        Some(!self.g6().gone)
    }
    fn output_now(&mut self) -> Option<Output> {
        let mut g = self.g6();
        match g.at_query.take() {
            Some(Event::Unplug) => g.gone = true,
            Some(Event::Close) => g.leaving = true,
            Some(Event::Ask(tx, c)) => tx.send(c).unwrap(),
            Some(Event::Panic) => {
                drop(g);
                panic!("a panic the test makes");
            }
            None => {}
        }
        (!g.gone && !g.silent).then_some(g.output)
    }
    fn mutes_switches(&self) -> bool {
        self.g6().wanted
    }
    fn playback_mute(&mut self, endpoint: Option<&str>) -> Result<(String, bool), String> {
        let g = self.g6();
        if g.unreadable || g.gone {
            return Err("no endpoint.".into());
        }
        assert!(endpoint.is_none_or(|e| e == "Speakers"));
        Ok(("Speakers".into(), g.muted))
    }
    fn set_playback_mute(&mut self, endpoint: &str, muted: bool) -> Result<(), String> {
        assert_eq!(endpoint, "Speakers");
        let mut g = self.g6();
        let what = if muted { "mute" } else { "unmute" };
        let fails = if muted {
            &mut g.mute_fails
        } else {
            &mut g.unmute_fails
        };
        let failed = *fails > 0;
        *fails = fails.saturating_sub(1);
        if failed || g.gone {
            g.log.push(format!("{what} failed"));
            return Err("no endpoint.".into());
        }
        g.muted = muted;
        g.log.push(what.into());
        if g.unmute_lies && !muted {
            return Err("sent, but not verified".into());
        }
        Ok(())
    }
    fn leaving(&self) -> bool {
        self.g6().leaving
    }
}

fn switch(to: Output) -> Cmd {
    Cmd::Write(Write {
        setting: Setting::Output,
        val: Val::Int(i64::from(to == Headphones)),
        target: Target::Hid(Action::SetOutput(to)),
        on: None,
    })
}

fn eq() -> Cmd {
    Cmd::Write(Write {
        setting: Setting::Eq,
        val: Val::On(true),
        target: Target::Hid(Action::Eq(true)),
        on: None,
    })
}

/// The person's own Mute button.
fn mute(on: bool) -> Cmd {
    Cmd::Write(Write {
        setting: Setting::MasterMute,
        val: Val::On(on),
        target: Target::Os(OsWrite::EndpointMute {
            flow: g6_osaudio::Flow::Playback,
            endpoint: None,
            muted: on,
        }),
        on: None,
    })
}

#[test]
fn playback_is_muted_from_the_switch_until_the_g6_confirms_it() {
    let g6 = Fake::new();
    let r = g6.turn(vec![switch(Headphones)]);
    assert_eq!(
        g6.g6().log,
        ["read", "mute", "to Headphones", "unmute", "read"],
        "the reads are not made muted"
    );
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].mute_notice, None);
    assert!(r[0].writes[0].result.is_ok());
    // other writes mute nothing
    let g6 = Fake::new();
    g6.turn(vec![eq(), Cmd::Read { user: true }]);
    assert_eq!(g6.told(), ["Eq"]);
}

/// The window never learns of the mute: not in the mixer it shows, its toasts, its pending values or its Undo.
#[test]
fn the_mute_is_not_shown_as_the_person_s() {
    let g6 = Fake::new();
    let mut m = Model::with_status(
        crate::sample::live_status(),
        Some(crate::sample::busy_mixer()),
    );
    m.status.output = Some("Speakers".into());
    let before = m.mixer.as_ref().and_then(|v| v.master.muted);
    assert_eq!(before, Some(false));
    let mut d = Desk::default();
    let t = Instant::now();
    let c = d
        .intent(
            &m,
            Setting::Output,
            Val::Int(1),
            crate::desk::Phase::Click,
            t,
        )
        .unwrap()
        .expect("a write");
    for r in g6.turn(vec![c, eq(), switch(Speakers), switch(Headphones)]) {
        let muted = |m: &Model| m.mixer.as_ref().and_then(|v| v.master.muted);
        let said = d.reconcile(&mut m, r, t);
        assert_eq!(muted(&m), before);
        assert_eq!(muted(&d.shown(&m)), before);
        assert!(!said.is_some_and(|t| t.text.to_lowercase().contains("mute")));
    }
    assert!(d.pending.is_empty());
    assert_eq!(d.undo, None);
}

#[test]
fn playback_muted_already_or_unreadable_or_not_wanted_is_left_alone() {
    let cases: [fn(&mut G6); 3] = [
        |g| g.muted = true,
        |g| g.unreadable = true,
        |g| g.wanted = false,
    ];
    for set in cases {
        let g6 = Fake::new();
        set(&mut g6.g6());
        let was = g6.g6().muted;
        let r = g6.turn(vec![switch(Headphones)]);
        assert_eq!(g6.told(), ["to Headphones"]);
        assert!(r[0].writes[0].result.is_ok());
        assert_eq!(r[0].mute_notice, None);
        assert_eq!(g6.g6().muted, was);
    }
}

#[test]
fn a_mute_that_fails_does_not_stop_the_switch() {
    let g6 = Fake::new();
    g6.g6().mute_fails = 1;
    let r = g6.turn(vec![switch(Headphones)]);
    // it may have been made all the same, so the unmute is owed
    assert_eq!(g6.told(), ["mute failed", "to Headphones", "unmute"]);
    assert!(r[0].writes[0].result.is_ok());
    assert_eq!(r[0].mute_notice, None);
}

#[test]
fn playback_is_unmuted_whatever_comes_of_the_switch() {
    type FailureCase = (&'static str, fn(&mut G6));
    let cases: [FailureCase; 3] = [
        ("send failed", |g| g.send_fails = true),
        ("to Headphones", |g| g.stubborn = true),
        ("to Headphones", |g| g.silent = true),
    ];
    for (sent, set) in cases {
        let g6 = Fake::new();
        set(&mut g6.g6());
        let r = g6.turn(vec![switch(Headphones), eq()]);
        assert_eq!(g6.told()[..3], ["mute", sent, "unmute"]);
        assert!(!g6.g6().muted);
        assert_eq!(r[0].mute_notice, None);
        // unmuted before the read-backs, which can take long
        let log = g6.g6().log.clone();
        let at = |s: &str| log.iter().position(|l| l == s).unwrap();
        assert_eq!(log[at("unmute") + 1], "read");
        assert!(!log[at("mute")..at("unmute")].contains(&"read".to_string()));
    }
}

#[test]
fn an_unmute_that_fails_is_tried_again_at_once() {
    let g6 = Fake::new();
    g6.g6().unmute_fails = UNMUTE_TRIES - 1;
    let r = g6.turn(vec![switch(Headphones)]);
    assert!(!g6.g6().muted);
    assert_eq!(r[0].mute_notice, None);
    // one that was made but says it failed is made
    let g6 = Fake::new();
    g6.g6().unmute_lies = true;
    let mut known = Known::default();
    let r = g6.turn_knowing(&mut known, vec![switch(Headphones)]);
    assert_eq!(r[0].mute_notice, None);
    assert_eq!(known.quiet.due(), None);
}

#[test]
fn an_unmute_that_keeps_failing_is_said_once_and_made_later() {
    let g6 = Fake::new();
    g6.g6().unmute_fails = UNMUTE_TRIES + 1;
    let mut known = Known::default();
    let r = g6.turn_knowing(&mut known, vec![switch(Headphones)]);
    let said = r[0].mute_notice.clone().expect("the person is told");
    assert!(said.contains("could not unmute it (no endpoint)"), "{said}");
    assert!(known.quiet.due().is_some());
    // it stands first among what the turn has to say, and the window shows the mute that is there
    let mut m = Model::with_status(crate::sample::live_status(), None);
    let t = Desk::default().reconcile(&mut m, r.into_iter().next().unwrap(), Instant::now());
    let t = t.expect("a toast");
    assert_eq!((t.text, t.setting), (said, Some(Setting::MasterMute)));
    assert_eq!(m.mixer.and_then(|v| v.master.muted), Some(true));
    // the next turn fails once more, quietly; the one after makes it
    let read = || vec![Cmd::Read { user: false }];
    assert_eq!(g6.turn_knowing(&mut known, read())[0].mute_notice, None);
    let r = g6.turn_knowing(&mut known, read());
    assert_eq!(r[0].mute_notice.as_deref(), Some(UNMUTED));
    assert!(!g6.g6().muted);
    assert_eq!(known.quiet.due(), None);
}

#[test]
fn a_second_switch_still_unmutes_what_the_first_could_not() {
    let g6 = Fake::new();
    g6.g6().unmute_fails = UNMUTE_TRIES;
    let mut known = Known::default();
    g6.turn_knowing(&mut known, vec![switch(Headphones)]);
    assert!(g6.g6().muted);
    let r = g6.turn_knowing(&mut known, vec![switch(Speakers)]);
    assert!(!g6.g6().muted, "not taken for a mute of the person's");
    assert_eq!(r[0].mute_notice.as_deref(), Some(UNMUTED));
}

#[test]
fn each_switch_of_a_queue_is_muted_on_its_own() {
    let g6 = Fake::new();
    let r = g6.turn(vec![switch(Headphones), eq(), switch(Speakers)]);
    assert_eq!(r.len(), 3);
    assert_eq!(
        g6.told(),
        [
            "mute",
            "to Headphones",
            "unmute",
            "Eq",
            "mute",
            "to Speakers",
            "unmute"
        ]
    );
}

#[test]
fn a_mute_asked_for_later_in_the_turn_wins() {
    let g6 = Fake::new();
    let mut known = Known::default();
    let r = g6.turn_knowing(&mut known, vec![switch(Headphones), eq(), mute(true)]);
    assert_eq!(
        g6.told(),
        ["mute", "to Headphones", "Eq muted", "person: true"]
    );
    assert!(g6.g6().muted);
    assert!(r.iter().all(|r| r.mute_notice.is_none()));
    // theirs from now on: nothing unmutes it
    g6.turn_knowing(&mut known, vec![Cmd::Read { user: false }]);
    assert!(g6.g6().muted);
    // an unmute asked for is made either way
    let g6 = Fake::new();
    g6.turn(vec![switch(Headphones), mute(false)]);
    assert!(!g6.g6().muted);
    // a mute that was there before the switch is the person's
    let g6 = Fake::new();
    g6.turn(vec![mute(true), switch(Headphones)]);
    assert_eq!(g6.told(), ["person: true", "to Headphones"]);
}

#[test]
fn a_mute_asked_for_that_is_not_written_leaves_nothing_muted() {
    // refused: the switch before it failed
    let g6 = Fake::new();
    g6.g6().send_fails = true;
    let r = g6.turn(vec![switch(Headphones), mute(true)]);
    assert!(r[1].writes[0].result.is_err());
    assert!(!g6.g6().muted);
    // the system doesn't take it
    let g6 = Fake::new();
    g6.g6().person_fails = true;
    let r = g6.turn(vec![switch(Headphones), mute(true)]);
    assert!(r[1].writes[0].result.is_err());
    assert!(!g6.g6().muted);
    assert_eq!(
        r[1].mixer.as_ref().and_then(|v| v.master.muted),
        Some(false)
    );
}

// ---- through the worker's loop ----

/// How long a test waits for the loop: generous, so a slow machine doesn't fail it.
const LONG: Duration = Duration::from_secs(10);

/// The worker's loop with `at_query` happening while the switch to Headphones is under way; `then` is run with its
/// results before it is hung up on. Gives whether the loop ended well.
fn looped(
    g6: &Fake,
    at_query: impl FnOnce(&Sender<Cmd>) -> Option<Event>,
    then: impl FnOnce(&mpsc::Receiver<ReadResult>),
) -> bool {
    let (cmds, rx) = mpsc::channel();
    let (tx, results) = mpsc::channel();
    g6.g6().at_query = at_query(&cmds);
    let mut dev = g6.clone();
    let thread = thread::spawn(move || {
        run(&mut dev, &rx, &Peak::default(), &mut |r| {
            if !matches!(r.presence, Some(crate::worker::PresenceReading::Check(_))) {
                let _ = tx.send(r);
            }
        });
    });
    cmds.send(switch(Headphones)).unwrap();
    then(&results);
    drop(cmds);
    let ended = thread.join().is_ok();
    // an event that waits holds a sender
    g6.g6().at_query = None;
    ended
}

#[test]
fn a_mute_clicked_during_the_switch_wins() {
    let g6 = Fake::new();
    let ended = looped(
        &g6,
        |tx| Some(Event::Ask(tx.clone(), mute(true))),
        |results| {
            for _ in 0..2 {
                let r = results.recv_timeout(LONG).unwrap();
                assert!(r.writes[0].result.is_ok());
            }
        },
    );
    assert!(ended);
    assert_eq!(g6.told(), ["mute", "to Headphones", "person: true"]);
    assert!(g6.g6().muted);
}

#[test]
fn a_g6_unplugged_half_way_is_unmuted_when_it_is_back() {
    let g6 = Fake::new();
    let ended = looped(
        &g6,
        |_| Some(Event::Unplug),
        |results| {
            let r = results.recv_timeout(LONG).unwrap();
            assert!(r.status.is_err());
            assert!(r.mute_notice.is_some_and(|t| t.contains("still muted")));
            assert!(g6.g6().muted);
            g6.g6().gone = false;
            let t = Instant::now();
            while results.recv_timeout(LONG).unwrap().mute_notice.as_deref() != Some(UNMUTED) {
                assert!(t.elapsed() < LONG);
            }
            assert!(!g6.g6().muted);
        },
    );
    assert!(ended);
}

#[test]
fn the_window_closing_during_the_switch_unmutes_at_once() {
    let g6 = Fake::new();
    // the G6 hasn't confirmed, and would be waited for
    g6.g6().stubborn = true;
    assert!(looped(&g6, |_| Some(Event::Close), |_| {}));
    assert!(!g6.g6().muted);
    assert_eq!(g6.told(), ["mute", "to Headphones", "unmute"]);

    // an unmute still owed is made as the loop ends
    let g6 = Fake::new();
    g6.g6().unmute_fails = UNMUTE_TRIES;
    g6.g6().leaving = false;
    assert!(looped(
        &g6,
        |_| None,
        |results| {
            assert!(results.recv_timeout(LONG).unwrap().mute_notice.is_some());
            g6.g6().leaving = true;
        }
    ));
    assert!(!g6.g6().muted);
}

#[test]
fn a_pause_ends_when_the_window_closes() {
    let g6 = Fake::new();
    let dev = g6.clone();
    let t = Instant::now();
    let thread = thread::spawn(move || pause(&dev, LONG * 10));
    thread::sleep(Duration::from_millis(30));
    g6.g6().leaving = true;
    thread.join().unwrap();
    assert!(t.elapsed() < LONG);
}

#[test]
fn a_panic_during_the_switch_unmutes() {
    let g6 = Fake::new();
    assert!(!looped(&g6, |_| Some(Event::Panic), |_| {}));
    assert!(!g6.g6().muted);
    assert_eq!(g6.told(), ["mute", "to Headphones", "unmute"]);
}
