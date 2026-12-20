//! Tests of `quiet`, through the worker's turns and its loop.

use super::*;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};

use g6_proto::memory::OutputSettings;
use g6_proto::model::Output;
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
    /// What was done, in order, and when.
    log: Vec<String>,
    times: Vec<Instant>,
    /// The note on disk: the endpoint it names.
    note: Option<String>,
    /// The note can't be written.
    no_disk: bool,
    /// The endpoint the Mute button sets, and the mute of the one that isn't "Speakers".
    default: &'static str,
    other_muted: bool,
    /// A mute is made but says it failed.
    mute_lies: bool,
    /// Every unmute fails until the window closes.
    busy: bool,
    /// The note can't be taken away this many times.
    unmark_fails: usize,
    /// The output query answers Speakers this many times more.
    late: usize,
    queries: usize,
    frames: usize,
    /// The output memory of a switch was given up unwritten.
    memory_dropped: bool,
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
    /// What happens at the first output query, and at the first read after it.
    at_query: Vec<Event>,
    at_read: Vec<Event>,
    clock: Option<Instant>,
    saved_eq: bool,
    restore_fails: bool,
    close_in_restore: bool,
    before_restore: Option<Event>,
    during_late_wait: Option<Event>,
    after_restore: Option<Event>,
    close_at_mute_read: bool,
    markers: usize,
    committed: bool,
    quick_answers: std::collections::VecDeque<Option<Output>>,
}

impl G6 {
    fn say(&mut self, what: String) {
        self.log.push(what);
        self.times.push(Instant::now());
    }

    /// When `what` was last done.
    fn when(&self, what: &str) -> Instant {
        self.times[self.log.iter().rposition(|l| l == what).unwrap()]
    }

    fn happen(&mut self, events: Vec<Event>) {
        for e in events {
            match e {
                Event::Unplug => self.gone = true,
                Event::Close => self.leaving = true,
                Event::Speakers => self.output = Speakers,
                Event::Ask(tx, c) => tx.send(c).unwrap(),
                Event::Default(name) => self.default = name,
                Event::Panic => panic!("a panic the test makes"),
            }
        }
    }
}

/// What a test changes on the fake before the turn.
type Set = fn(&mut G6);

enum Event {
    Unplug,
    Close,
    Speakers,
    Ask(Sender<Cmd>, Cmd),
    /// The system's default moves to another endpoint of the G6.
    Default(&'static str),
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
            times: Vec::new(),
            note: None,
            no_disk: false,
            default: "Speakers",
            other_muted: false,
            mute_lies: false,
            busy: false,
            unmark_fails: 0,
            late: 0,
            queries: 0,
            frames: 0,
            memory_dropped: false,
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
            at_query: Vec::new(),
            at_read: Vec::new(),
            clock: None,
            saved_eq: false,
            restore_fails: false,
            close_in_restore: false,
            before_restore: None,
            during_late_wait: None,
            after_restore: None,
            close_at_mute_read: false,
            markers: 0,
            committed: false,
            quick_answers: Default::default(),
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
    fn send(&mut self, w: &Write, r: &[HidReport]) -> Result<(), String> {
        let mut g = self.g6();
        if let Target::Hid(Action::SetOutput(to)) = w.target
            && r != g6_proto::commands::select_output(to)
        {
            g.say("restore".into());
            g.leaving |= g.close_in_restore;
            if let Some(event) = g.after_restore.take() {
                g.happen(vec![event]);
            }
            return if g.gone || g.restore_fails {
                Err("restore failed".into())
            } else {
                Ok(())
            };
        }
        if g.gone || g.send_fails {
            g.say("send failed".into());
            return Err("the write failed".into());
        }
        if let Target::Hid(Action::SetOutput(o)) = &w.target {
            g.say(format!("to {}", o.name()));
            if !g.stubborn {
                g.output = *o;
            }
        } else {
            let muted = if g.muted { " muted" } else { "" };
            g.say(format!("{:?}{muted}", w.setting));
        }
        Ok(())
    }
    fn os_write(&mut self, w: &Write, os: &OsWrite) -> Result<(), String> {
        let mut g = self.g6();
        if g.person_fails {
            return Err("refused".into());
        }
        if let (Setting::MasterMute, OsWrite::EndpointMute { muted, .. }) = (w.setting, os) {
            if g.default == "Speakers" {
                g.muted = *muted;
            } else {
                g.other_muted = *muted;
            }
            g.say(format!("person: {muted}"));
        }
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        let mut g = self.g6();
        g.say("read".into());
        if g.at_query.is_empty() {
            let events = std::mem::take(&mut g.at_read);
            g.happen(events);
        }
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
        self.g6().frames += 1;
        Ok(())
    }
    fn mark_mute(&mut self, endpoint: &str) -> Result<(), String> {
        let mut g = self.g6();
        g.markers += 1;
        if g.no_disk {
            return Err("the disk is full".into());
        }
        g.note = Some(endpoint.into());
        Ok(())
    }
    fn unmark_mute(&mut self) -> bool {
        let mut g = self.g6();
        if g.unmark_fails > 0 {
            g.unmark_fails -= 1;
            return false;
        }
        g.note = None;
        true
    }
    fn marked_mute(&mut self) -> Option<String> {
        self.g6().note.clone()
    }
    fn switch_sent(&mut self, sent: bool) {
        let mut g = self.g6();
        g.memory_dropped |= !sent;
        g.committed |= sent;
    }
    fn end_frames(&mut self) {}
    fn present(&mut self) -> Option<bool> {
        Some(!self.g6().gone)
    }
    fn output_now(&mut self) -> Option<Output> {
        let mut g = self.g6();
        g.queries += 1;
        let events = std::mem::take(&mut g.at_query);
        g.happen(events);
        if let Some(answer) = g.quick_answers.pop_front() {
            return answer;
        }
        if g.late > 0 {
            g.late -= 1;
            return Some(Speakers);
        }
        let answer = (!g.gone && !g.silent).then_some(g.output);
        if g.saved_eq && answer == Some(Headphones) {
            g.say("confirmed".into());
        }
        answer
    }
    fn output_after_read(&mut self) -> Option<Output> {
        let g = self.g6();
        (!g.gone && !g.silent).then_some(g.output)
    }
    fn output_memory(&mut self, _: &DeviceStatus, _: Output) -> Option<OutputSettings> {
        self.g6().saved_eq.then_some(OutputSettings {
            eq: Some(true),
            ..Default::default()
        })
    }
    fn output_clock(&self) -> Instant {
        self.g6().clock.unwrap_or_else(Instant::now)
    }
    fn output_pause(&mut self, delay: Duration) {
        let mut g = self.g6();
        if let Some(clock) = &mut g.clock {
            *clock += delay;
            if delay == UNMUTE_SETTLE {
                let event = if g.log.iter().any(|s| s == "unmute") {
                    g.during_late_wait.take()
                } else {
                    g.before_restore.take()
                };
                if let Some(event) = event {
                    g.happen(vec![event]);
                }
            }
        } else {
            drop(g);
            pause(self, delay);
        }
    }
    fn mutes_switches(&self) -> bool {
        self.g6().wanted
    }
    fn playback_mute(&mut self, endpoint: Option<&str>) -> Result<(String, bool), String> {
        let mut g = self.g6();
        if endpoint.is_none() && g.close_at_mute_read {
            g.leaving = true;
        }
        if g.unreadable || g.gone {
            return Err("no endpoint.".into());
        }
        match endpoint.unwrap_or(g.default) {
            "Speakers" => Ok(("Speakers".into(), g.muted)),
            "SPDIF-Out" => Ok(("SPDIF-Out".into(), g.other_muted)),
            _ => Err("no such endpoint.".into()),
        }
    }
    fn set_playback_mute(&mut self, endpoint: &str, muted: bool) -> Result<(), String> {
        let mut g = self.g6();
        assert_eq!(
            g.note.as_deref(),
            Some(endpoint),
            "the note is on disk whenever the mute is written"
        );
        if endpoint != "Speakers" {
            return Err("no such endpoint.".into());
        }
        let what = if muted { "mute" } else { "unmute" };
        let busy = !muted && g.busy && !g.leaving;
        let fails = if muted {
            &mut g.mute_fails
        } else {
            &mut g.unmute_fails
        };
        let failed = *fails > 0;
        *fails = fails.saturating_sub(1);
        if failed || busy || g.gone {
            g.say(format!("{what} failed"));
            return Err("no endpoint.".into());
        }
        g.muted = muted;
        g.say(what.into());
        if (g.unmute_lies && !muted) || (g.mute_lies && muted) {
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

#[test]
fn closing_during_the_mute_state_read_owes_nothing() {
    let g6 = Fake::new();
    g6.g6().close_at_mute_read = true;
    let result = g6.turn(vec![switch(Headphones)]);
    assert_eq!(
        result[0].writes[0].result,
        Err("not sent: the window is closing".into())
    );
    let g = g6.g6();
    assert_eq!(g.markers, 0);
    assert_eq!(g.note, None);
    assert!(!g.muted);
    assert!(g.log.iter().all(|s| s == "read"));
}

#[test]
fn a_confirmed_restore_runs_before_unmute_and_failure_still_unmutes() {
    for (wanted, fail) in [(true, false), (true, true), (false, false)] {
        let g6 = Fake::new();
        {
            let mut g = g6.g6();
            g.wanted = wanted;
            g.saved_eq = true;
            g.restore_fails = fail;
            g.clock = Some(Instant::now());
        }
        let r = g6.turn(vec![switch(Headphones)]);
        assert!(r[0].writes[0].result.is_ok());
        assert_eq!(r[0].writes[0].follow_up.is_some(), fail);
        assert_eq!(r[0].accepted_output, Some(Headphones));
        assert_eq!(g6.g6().committed, !fail);
        assert_eq!(
            g6.told(),
            if wanted {
                vec!["mute", "to Headphones", "confirmed", "restore", "unmute"]
            } else {
                vec!["to Headphones", "confirmed", "restore"]
            }
        );
        assert_eq!(g6.g6().note, None);
    }
}

#[test]
fn an_unconfirmed_or_interrupted_restore_never_leaves_playback_muted() {
    for stage in [
        "unconfirmed",
        "query",
        "settling",
        "restoring",
        "unplug",
        "moved",
        "silent-other",
    ] {
        let g6 = Fake::new();
        {
            let mut g = g6.g6();
            g.clock = Some(Instant::now());
            g.saved_eq = true;
            match stage {
                "unconfirmed" => g.stubborn = true,
                "query" => g.at_query.push(Event::Close),
                "settling" => g.before_restore = Some(Event::Close),
                "restoring" => g.close_in_restore = true,
                "unplug" => g.before_restore = Some(Event::Unplug),
                "moved" => g.before_restore = Some(Event::Speakers),
                "silent-other" => {
                    g.stubborn = true;
                    g.quick_answers = [Some(Headphones), None].into();
                }
                _ => unreachable!(),
            }
        }
        let mut known = Known::default();
        let r = g6.turn_knowing(&mut known, vec![switch(Headphones)]);
        assert_eq!(
            g6.g6()
                .log
                .iter()
                .filter(|s| s.as_str() == "restore")
                .count(),
            usize::from(matches!(stage, "query" | "settling" | "restoring")),
            "{stage}"
        );
        if matches!(stage, "query" | "settling") {
            let g = g6.g6();
            let pos = |what| g.log.iter().position(|s| s == what).unwrap();
            assert!(pos("unmute") < pos("restore"), "{stage}");
        }
        if stage == "moved" {
            assert!(!g6.g6().committed);
        }
        if stage == "unplug" {
            assert!(r[0].mute_notice.is_some());
            assert!(r[0].writes[0].follow_up.is_some());
            assert!(known.quiet.holds());
            assert!(g6.g6().note.is_some());
            g6.g6().gone = false;
            let mut dev = g6.clone();
            assert_eq!(
                known.quiet.release(&mut dev, None).as_deref(),
                Some(UNMUTED)
            );
        }
        assert!(!g6.g6().muted, "{stage}");
        assert_eq!(g6.g6().note, None, "{stage}");
    }
}

#[test]
fn a_full_read_decides_whether_to_restore_after_a_doubtful_quick_answer() {
    for quick in [Some(Speakers), None] {
        let g6 = Fake::new();
        {
            let mut g = g6.g6();
            g.clock = Some(Instant::now());
            g.saved_eq = true;
            g.quick_answers = [Some(Headphones), quick].into();
        }
        let r = g6.turn(vec![switch(Headphones)]);
        let g = g6.g6();
        let restores: Vec<_> = g
            .log
            .iter()
            .enumerate()
            .filter(|(_, s)| *s == "restore")
            .collect();
        assert_eq!(restores.len(), 1);
        assert!(g.log.iter().position(|s| s == "unmute").unwrap() < restores[0].0);
        assert!(g.committed && g.note.is_none() && !g.muted);
        assert!(r[0].writes[0].follow_up.is_none());
    }
}

#[test]
fn a_late_restore_needs_a_fresh_answer_and_must_hold_through_read_back() {
    for (answers, moves_before, moves_after) in [
        (vec![None, None, None], true, false),
        (vec![None, Some(Headphones)], false, false),
        (vec![Some(Headphones)], false, true),
    ] {
        let g6 = Fake::new();
        {
            let mut g = g6.g6();
            g.clock = Some(Instant::now());
            g.saved_eq = true;
            g.quick_answers = [Some(Headphones), None]
                .into_iter()
                .chain(answers)
                .collect();
            g.during_late_wait = moves_before.then_some(Event::Speakers);
            g.after_restore = moves_after.then_some(Event::Speakers);
        }
        let r = g6.turn(vec![switch(Headphones)]);
        let g = g6.g6();
        assert_eq!(
            g.log.iter().filter(|s| *s == "restore").count(),
            usize::from(!moves_before)
        );
        assert_eq!(g.committed, !moves_before && !moves_after);
        assert!(g.note.is_none() && !g.muted);
        assert_eq!(
            r[0].writes[0].follow_up.as_deref(),
            moves_before
                .then_some("The output switched, but its saved EQ and SBX were not restored.")
        );
    }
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
    assert_eq!(g6.g6().note, None);
    // what was on its way to the G6 is played out before the switch
    let g = g6.g6();
    assert!(g.when("to Headphones") - g.when("mute") >= MUTE_LEAD);
    drop(g);
    // only the output switched to counts, and it is given its time to settle
    let g6 = Fake::new();
    g6.g6().late = 2;
    g6.turn(vec![switch(Headphones)]);
    let g = g6.g6();
    assert_eq!(g.queries, 3);
    assert!(g.when("unmute") - g.when("to Headphones") >= CONFIRM_GAP * 2 + UNMUTE_SETTLE);
    drop(g);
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
    let cases: [Set; 3] = [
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
    let mut known = Known::default();
    let r = g6.turn_knowing(&mut known, vec![switch(Headphones)]);
    // it reads unmuted: nothing is owed, and nothing waited for. One that lands late is undone in advance.
    assert_eq!(g6.told(), ["mute failed", "unmute", "to Headphones"]);
    assert_eq!(g6.g6().queries, 0);
    assert!(!known.quiet.holds());
    assert_eq!(g6.g6().note, None);
    assert!(r[0].writes[0].result.is_ok());
    assert_eq!(r[0].mute_notice, None);
    // one that was made but says it failed is owed its unmute
    let g6 = Fake::new();
    g6.g6().mute_lies = true;
    g6.turn(vec![switch(Headphones)]);
    assert_eq!(g6.told(), ["mute", "to Headphones", "unmute"]);
}

#[test]
fn playback_is_unmuted_whatever_comes_of_the_switch() {
    let cases: [(&str, Set); 3] = [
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
    assert_eq!(g6.g6().note, None, "theirs: no later start undoes it");
    // the window shows (and saves) it only once it is theirs
    let shown: Vec<_> = r
        .iter()
        .map(|r| r.mixer.as_ref().and_then(|v| v.master.muted))
        .collect();
    assert_eq!(shown, [Some(false), Some(true)]);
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
    at_query: impl FnOnce(&Sender<Cmd>) -> Vec<Event>,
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
    thread.join().is_ok()
}

#[test]
fn a_mute_clicked_during_the_switch_wins() {
    let g6 = Fake::new();
    let ended = looped(
        &g6,
        |tx| vec![Event::Ask(tx.clone(), mute(true))],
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
        |_| vec![Event::Unplug],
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
    assert!(looped(&g6, |_| vec![Event::Close], |_| {}));
    assert!(!g6.g6().muted);
    assert_eq!(g6.g6().queries, 1, "not waited for");
    assert_eq!(g6.told(), ["mute", "to Headphones", "unmute"]);

    // an unmute still owed is made as the loop ends
    let g6 = Fake::new();
    g6.g6().unmute_fails = UNMUTE_TRIES;
    g6.g6().leaving = false;
    assert!(looped(
        &g6,
        |_| Vec::new(),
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
    assert!(!looped(&g6, |_| vec![Event::Panic], |_| {}));
    assert!(!g6.g6().muted);
    assert_eq!(g6.told(), ["mute", "to Headphones", "unmute"]);
}

/// A panic leaves nothing muted, not even for a mute that was asked for and never written.
#[test]
fn a_panic_after_a_mute_was_asked_for_unmutes() {
    let g6 = Fake::new();
    g6.g6().at_read = vec![Event::Panic];
    let ended = looped(&g6, |tx| vec![Event::Ask(tx.clone(), mute(true))], |_| {});
    // the read before the switch comes first: at_read waits for the query
    assert!(!ended);
    assert!(!g6.g6().muted);
    assert_eq!(g6.g6().note, None);
}

/// The unmute is tried again while the G6 stays plugged in and nobody does anything.
#[test]
fn an_unmute_that_failed_is_made_by_the_idle_worker() {
    let g6 = Fake::new();
    g6.g6().unmute_fails = UNMUTE_TRIES + 2;
    assert!(looped(
        &g6,
        |_| Vec::new(),
        |results| {
            let r = results.recv_timeout(LONG).unwrap();
            assert!(r.mute_notice.is_some_and(|t| t.contains("still muted")));
            let r = results.recv_timeout(LONG).unwrap();
            assert_eq!(r.mute_notice.as_deref(), Some(UNMUTED));
            assert!(r.writes.is_empty() && !r.user);
            assert!(!g6.g6().muted);
            assert_eq!(g6.g6().note, None);
        }
    ));
}

/// Mute, then Mute or Unmute, and the window closes before either is written: the last one counts.
#[test]
fn the_last_mute_asked_for_counts_when_the_window_closes() {
    for (last, left) in [(false, false), (true, true)] {
        let g6 = Fake::new();
        let ended = looped(
            &g6,
            |tx| {
                g6.g6().at_read = vec![Event::Ask(tx.clone(), mute(last)), Event::Close];
                vec![Event::Ask(tx.clone(), mute(true))]
            },
            |_| {},
        );
        assert!(ended);
        assert_eq!(g6.g6().muted, left, "asked for last: {last}");
        assert_eq!(g6.g6().note, None);
        assert!(!g6.told().iter().any(|l| l.starts_with("person")));
    }
}

/// A mute that would have been refused, the switch before it having failed, is no reason to stay muted.
#[test]
fn a_mute_after_a_failed_switch_does_not_outlive_the_window() {
    for set in [
        (|g| g.send_fails = true) as Set,
        (|g| g.stubborn = true) as Set,
    ] {
        let g6 = Fake::new();
        set(&mut g6.g6());
        let mut q = Queue::default();
        q.add(switch(Headphones));
        q.add(mute(true));
        let mut known = Known::default();
        let mut dev = g6.clone();
        let mut results = 0;
        serve_parts_seen(&mut dev, q, &mut known, &mut |_| {
            results += 1;
            g6.g6().leaving = true;
        });
        assert_eq!(results, 1, "the mute was never served");
        known.quiet.end(&mut dev);
        assert!(!g6.g6().muted);
        assert_eq!(g6.g6().note, None);
    }
}

#[test]
fn a_mute_taken_back_is_not_waited_for() {
    let g6 = Fake::new();
    let mut dev = g6.clone();
    let mut q = Quiet::default();
    q.begin(&mut dev);
    assert_eq!(q.release(&mut dev, Some(true)), None);
    assert!(g6.g6().muted);
    assert_eq!(q.disguised(), Some("Speakers"));
    // nothing new asked for: still theirs
    assert_eq!(q.release(&mut dev, None), None);
    assert!(g6.g6().muted);
    assert_eq!(q.release(&mut dev, Some(false)), None);
    assert!(!g6.g6().muted);
}

/// The default endpoint moved during the switch: the person's mute goes to the other one, and ours is still undone.
#[test]
fn a_mute_on_another_endpoint_leaves_ours_to_be_undone() {
    let g6 = Fake::new();
    assert!(looped(
        &g6,
        |tx| vec![
            Event::Default("SPDIF-Out"),
            Event::Ask(tx.clone(), mute(true)),
        ],
        |results| {
            for _ in 0..2 {
                assert!(results.recv_timeout(LONG).unwrap().writes[0].result.is_ok());
            }
            let g = g6.g6();
            assert!(g.other_muted, "theirs");
            assert!(!g.muted, "ours, undone with their write");
            assert_eq!(g.note, None);
        }
    ));
}

/// The unmute goes before the lighting effect's colour as the window closes, which waits for a bounded time.
#[test]
fn the_unmute_goes_first_as_the_window_closes() {
    use crate::worker::EffectRun;
    let g6 = Fake::new();
    g6.g6().busy = true;
    let (cmds, rx) = mpsc::channel();
    let mut dev = g6.clone();
    let thread = thread::spawn(move || run(&mut dev, &rx, &Peak::default(), &mut |_| {}));
    cmds.send(switch(Headphones)).unwrap();
    cmds.send(Cmd::Effect(EffectRun {
        effect: g6_proto::effects::Effect::Cycle,
        period: 6.0,
        rgb: None,
        restore: [1, 2, 3],
    }))
    .unwrap();
    let t = Instant::now();
    while g6.g6().frames == 0 || !g6.g6().muted {
        assert!(t.elapsed() < LONG);
        thread::sleep(Duration::from_millis(1));
    }
    {
        // in one step for the worker, which needs the lock to unmute
        let mut g = g6.g6();
        g.leaving = true;
        drop(cmds);
    }
    thread.join().unwrap();
    let g = g6.g6();
    assert!(!g.muted);
    let index = |what| g.log.iter().rposition(|entry| entry == what).unwrap();
    assert!(index("unmute") < index("Colour"));
}

/// The window closes during the read before the switch: the switch isn't sent, with its settings missing and unmuted.
#[test]
fn a_switch_whose_first_read_was_cut_short_is_not_sent() {
    let g6 = Fake::new();
    g6.g6().at_read = vec![Event::Close];
    let mut known = Known::default();
    let r = g6.turn_knowing(&mut known, vec![switch(Headphones)]);
    assert_eq!(
        r[0].writes[0].result,
        Err("not sent: the window is closing".into())
    );
    assert!(g6.told().is_empty(), "{:?}", g6.told());
    assert!(g6.g6().memory_dropped, "the output memory stays as it was");
    assert!(!known.quiet.holds());
}

// ---- the note on disk ----

#[test]
fn without_the_note_nothing_is_muted() {
    let g6 = Fake::new();
    g6.g6().no_disk = true;
    let r = g6.turn(vec![switch(Headphones)]);
    assert_eq!(g6.told(), ["to Headphones"]);
    assert!(r[0].writes[0].result.is_ok());
}

#[test]
fn the_note_stays_until_the_unmute_is_made() {
    let g6 = Fake::new();
    g6.g6().unmute_fails = UNMUTE_TRIES * 2;
    let mut known = Known::default();
    g6.turn_knowing(&mut known, vec![switch(Headphones)]);
    assert_eq!(g6.g6().note.as_deref(), Some("Speakers"));
    known.quiet.end(&mut g6.clone());
    assert!(g6.g6().muted);
    assert_eq!(
        g6.g6().note.as_deref(),
        Some("Speakers"),
        "the next start's"
    );
}

/// A run that was killed left playback muted. The next one starts without the G6, which is plugged in later, and with
/// the option turned off.
#[test]
fn what_a_killed_run_left_muted_is_unmuted_when_the_g6_is_there() {
    let g6 = Fake::new();
    {
        let mut g = g6.g6();
        g.note = Some("Speakers".into());
        g.muted = true;
        g.wanted = false;
        g.gone = true;
    }
    let (cmds, rx) = mpsc::channel();
    let (tx, results) = mpsc::channel::<ReadResult>();
    let mut dev = g6.clone();
    let thread = thread::spawn(move || {
        run(&mut dev, &rx, &Peak::default(), &mut |r| {
            if !matches!(r.presence, Some(crate::worker::PresenceReading::Check(_))) {
                let _ = tx.send(r);
            }
        });
    });
    cmds.send(Cmd::Read { user: false }).unwrap();
    let r = results.recv_timeout(LONG).unwrap();
    assert!(r.status.is_err());
    assert_eq!(r.mute_notice, None, "no G6 yet is no news");
    thread::sleep(PRESENCE_EVERY * 3);
    assert_eq!(g6.g6().note.as_deref(), Some("Speakers"));
    g6.g6().gone = false;
    let r = results.recv_timeout(LONG).unwrap();
    assert_eq!(r.mute_notice.as_deref(), Some(UNMUTED));
    assert!(!g6.g6().muted);
    assert_eq!(g6.g6().note, None);
    drop(cmds);
    thread.join().unwrap();
}

#[test]
fn a_debt_settled_since_is_dropped_without_a_write() {
    let g6 = Fake::new();
    g6.g6().note = Some("Speakers".into());
    let mut dev = g6.clone();
    let mut q = Quiet::load(&mut dev);
    assert!(q.holds() && q.due().is_some());
    assert_eq!(q.release(&mut dev, None), None);
    assert!(g6.g6().log.is_empty());
    assert_eq!(g6.g6().note, None);
    assert!(!q.holds());
}

#[test]
fn the_note_names_its_endpoint_and_a_damaged_one_is_removed() {
    let dir = std::env::temp_dir().join(format!("g6-gui-muted-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join(FILE);
    assert_eq!(marked(&path), None);
    unmark(&path);
    for name in ["Speakers", "Lautsprecher (x) é"] {
        mark(&path, name).unwrap();
        assert_eq!(marked(&path).as_deref(), Some(name));
        assert!(path.exists(), "read, not settled");
    }
    unmark(&path);
    assert!(!path.exists());
    for damaged in [
        &b""[..],
        b"muted ",
        b"muted \n",
        b"muted Spea",
        b"x\n",
        b"\xff\xfe",
    ] {
        std::fs::write(&path, damaged).unwrap();
        assert_eq!(marked(&path), None, "{damaged:?}");
        assert!(!path.exists(), "{damaged:?}");
    }
    // a folder that can't be made
    std::fs::write(dir.join("file"), "x").unwrap();
    assert!(mark(&dir.join("file").join(FILE), "Speakers").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The default moved to another endpoint and the window closes before the person's mute is written: it would have gone
/// there, so ours is undone.
#[test]
fn closing_leaves_only_the_endpoint_the_person_s_mute_was_for() {
    let g6 = Fake::new();
    g6.g6().at_read = vec![Event::Close];
    assert!(looped(
        &g6,
        |tx| vec![
            Event::Default("SPDIF-Out"),
            Event::Ask(tx.clone(), mute(true)),
        ],
        |_| {},
    ));
    assert!(!g6.g6().muted);
    assert_eq!(g6.g6().note, None);
}

/// A mute written to who knows where is no reason to leave ours.
#[test]
fn a_mute_written_to_an_unknown_endpoint_leaves_ours_to_be_undone() {
    let g6 = Fake::new();
    let mut dev = g6.clone();
    let mut q = Quiet::default();
    q.begin(&mut dev);
    q.release(&mut dev, Some(true));
    q.person(&mut dev, None);
    assert!(q.holds());
    assert_eq!(q.release(&mut dev, None), None);
    assert!(!g6.g6().muted);
}

/// The G6 contradicts a switch, so nothing after it in the turn is sent: none of those mutes is waited for.
#[test]
fn refused_mutes_do_not_keep_playback_muted() {
    let g6 = Fake::new();
    g6.g6().stubborn = true;
    let mut q = Queue::default();
    for c in [switch(Headphones), mute(true), switch(Speakers), mute(true)] {
        q.add(c);
    }
    let mut muted = Vec::new();
    serve_parts_seen(&mut g6.clone(), q, &mut Known::default(), &mut |r| {
        muted.push((r.writes[0].setting, g6.g6().muted));
    });
    assert_eq!(
        muted[1..],
        [
            (Setting::MasterMute, false),
            (Setting::Output, false),
            (Setting::MasterMute, false)
        ]
    );
}

/// The endpoint muted was renamed or disabled since: it is said once, and switches are muted again.
#[test]
fn a_debt_for_an_endpoint_that_is_gone_ends() {
    let g6 = Fake::new();
    g6.g6().note = Some("Old name".into());
    let (cmds, rx) = mpsc::channel();
    let (tx, results) = mpsc::channel::<ReadResult>();
    let mut dev = g6.clone();
    let thread = thread::spawn(move || {
        run(&mut dev, &rx, &Peak::default(), &mut |r| {
            if !matches!(r.presence, Some(crate::worker::PresenceReading::Check(_))) {
                let _ = tx.send(r);
            }
        });
    });
    let said = results
        .recv_timeout(LONG)
        .expect("the worker says so on its own")
        .mute_notice
        .expect("a notice");
    assert!(
        said.starts_with("Old name was renamed or turned off"),
        "{said}"
    );
    assert_eq!(g6.g6().note, None);
    cmds.send(switch(Headphones)).unwrap();
    let r = results.recv_timeout(LONG).unwrap();
    assert_eq!(r.mute_notice, None, "said once");
    assert_eq!(g6.told(), ["mute", "to Headphones", "unmute"]);
    drop(cmds);
    thread.join().unwrap();
}

/// A G6 plugged in brings its endpoints one by one: one that is late is not gone, and tries close together don't count
/// as time passing.
#[test]
fn a_late_endpoint_is_not_gone() {
    let g6 = Fake::new();
    g6.g6().note = Some("Late".into());
    let mut dev = g6.clone();
    let mut q = Quiet::load(&mut dev);
    let away = |away: bool| g6.g6().gone = away;
    for _ in 0..GONE_TRIES {
        // nothing of the G6 is there, over any time
        away(true);
        assert!(!q.is_gone(&mut dev, "Late", true));
        thread::sleep(PRESENCE_EVERY);
    }
    away(false);
    for _ in 1..GONE_TRIES {
        assert!(!q.is_gone(&mut dev, "Late", true), "too few");
    }
    // found once: counted from the start again
    assert!(!q.is_gone(&mut dev, "Late", false));
    assert_eq!(q.missing, None);
    for _ in 1..GONE_TRIES {
        assert!(!q.is_gone(&mut dev, "Late", true));
    }
    thread::sleep(PRESENCE_EVERY * 2);
    assert!(q.is_gone(&mut dev, "Late", true));
    // often enough, but within a moment (the first is put in the future, so a slow machine changes nothing)
    q.missing = Some((Instant::now() + LONG, GONE_TRIES));
    assert!(!q.is_gone(&mut dev, "Late", true));
}

/// A note that can't be taken away would have the next start undo a mute of the person's: it is tried again while the
/// worker idles, and as it ends.
#[test]
fn a_note_that_stays_is_taken_away_later() {
    let g6 = Fake::new();
    g6.g6().unmark_fails = 2;
    assert!(looped(
        &g6,
        |_| Vec::new(),
        |results| {
            assert_eq!(results.recv_timeout(LONG).unwrap().mute_notice, None);
            let t = Instant::now();
            while g6.g6().note.is_some() {
                assert!(t.elapsed() < LONG, "the idle worker left the note");
                thread::sleep(Duration::from_millis(1));
            }
        }
    ));
    let g6 = Fake::new();
    g6.g6().unmark_fails = 1;
    let mut known = Known::default();
    g6.turn_knowing(&mut known, vec![switch(Headphones)]);
    assert!(g6.g6().note.is_some() && !g6.g6().muted);
    assert!(!known.quiet.holds(), "nothing is owed for it");
    known.quiet.end(&mut g6.clone());
    assert_eq!(g6.g6().note, None);
}

#[test]
fn a_note_that_cannot_be_removed_is_emptied_or_said_to_be_there() {
    let dir = std::env::temp_dir().join(format!("g6-gui-unmark-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // a folder in its place can be neither removed as a file nor emptied
    let path = dir.join(FILE);
    std::fs::create_dir_all(&path).unwrap();
    assert!(!unmark(&path));
    std::fs::remove_dir(&path).unwrap();
    assert!(unmark(&path), "not there");
    // held by a program that lets it be written but not removed
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        mark(&path, "Speakers").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .open(&path)
            .unwrap();
        assert!(unmark(&path));
        drop(held);
        assert!(path.exists());
        assert_eq!(marked(&path), None, "it names nothing any more");
        assert!(!path.exists());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
