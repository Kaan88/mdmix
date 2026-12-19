//! Tests of `watch`, alone and through the worker's loop.

use super::*;
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use g6_proto::effects::Effect;
use g6_proto::plan::Action;
use g6_proto::status::DeviceStatus;
use g6_proto::wire::HidReport;

use crate::intent::{OsWrite, Setting, Target, Val};
use crate::model::MixerView;
use crate::worker::{Cmd, EffectRun, Peak, ReadResult, Write, run};

use Output::{Headphones, Speakers};

/// What the test and the worker's thread share of the fake G6.
struct G6 {
    output: Output,
    /// Answers the output query gives first, in place of the truth.
    answers: VecDeque<Option<Output>>,
    /// The output query is never answered.
    silent: bool,
    /// The G6 answers its output only after this many status reads show the old one.
    lag: usize,
    target: Output,
    queries: usize,
    presents: usize,
    reads: usize,
    sent: usize,
    frames: usize,
    /// What the per-output memory was told: an output seen, or how a switch of ours went.
    memory: Vec<String>,
    cli_target: Option<Output>,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<G6>>);

impl Fake {
    fn new() -> Fake {
        Fake(Arc::new(Mutex::new(G6 {
            output: Speakers,
            answers: VecDeque::new(),
            silent: false,
            lag: 0,
            target: Speakers,
            queries: 0,
            presents: 0,
            reads: 0,
            sent: 0,
            frames: 0,
            memory: Vec::new(),
            cli_target: None,
        })))
    }
    fn g6(&self) -> MutexGuard<'_, G6> {
        self.0.lock().unwrap()
    }
    /// The G6 switches on its own, as at its headphone jack.
    fn jack(&self, to: Output) {
        let mut g = self.g6();
        g.output = to;
        g.target = to;
    }
}

impl Device for Fake {
    fn send(&mut self, w: &Write, _r: &[HidReport]) -> Result<(), String> {
        let mut g = self.g6();
        g.sent += 1;
        if let Target::Hid(Action::SetOutput(o)) = &w.target {
            g.target = *o;
            if g.lag == 0 {
                g.output = *o;
            }
        }
        Ok(())
    }
    fn os_write(&mut self, _w: &Write, _os: &OsWrite) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<DeviceStatus, String> {
        let mut g = self.g6();
        g.reads += 1;
        let mut s = crate::sample::live_status();
        s.output = Some(g.output.name().into());
        Ok(s)
    }
    fn mixer(&mut self) -> Option<MixerView> {
        None
    }
    fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
        self.g6().frames += 1;
        Ok(())
    }
    fn end_frames(&mut self) {}
    fn present(&mut self) -> Option<bool> {
        self.g6().presents += 1;
        Some(true)
    }
    fn output_now(&mut self) -> Option<Output> {
        let mut g = self.g6();
        g.queries += 1;
        if g.silent {
            return None;
        }
        let o = g.output;
        g.answers.pop_front().unwrap_or(Some(o))
    }
    fn found_on(&mut self, now: Output) -> bool {
        let mut g6 = self.g6();
        g6.memory.push(format!("found on {}", now.name()));
        g6.cli_target.take() != Some(now)
    }
    fn switch_sent(&mut self, _sent: bool) {
        self.g6().memory.push("sent".into());
    }
    fn switch_unsure(&mut self) {
        self.g6().memory.push("unsure".into());
    }
}

/// How long a test waits for the loop: generous, so a slow machine doesn't fail it.
const LONG: Duration = Duration::from_secs(10);

struct Rig {
    g6: Fake,
    cmds: Sender<Cmd>,
    results: Receiver<ReadResult>,
    thread: thread::JoinHandle<()>,
}

impl Rig {
    /// The worker's loop on a thread, after its first read.
    fn new() -> Rig {
        let g6 = Fake::new();
        let (cmds, rx) = mpsc::channel();
        let (tx, results) = mpsc::channel();
        let mut dev = g6.clone();
        let thread = thread::spawn(move || {
            run(&mut dev, &rx, &Peak::default(), &mut |r| {
                if !matches!(r.presence, Some(crate::worker::PresenceReading::Check(_))) {
                    let _ = tx.send(r);
                }
            });
        });
        let rig = Rig {
            g6,
            cmds,
            results,
            thread,
        };
        rig.cmds.send(Cmd::Read { user: false }).unwrap();
        let first = rig.next();
        assert_eq!(first.outside, None, "the first read is no switch");
        rig
    }
    fn next(&self) -> ReadResult {
        self.results.recv_timeout(LONG).expect("a result")
    }
    /// Waits until the G6 was asked for its output `n` more times.
    fn queries(&self, n: usize) {
        let until = self.g6.g6().queries + n;
        let t = Instant::now();
        while self.g6.g6().queries < until {
            assert!(t.elapsed() < LONG, "the worker stopped asking");
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn close(self) -> Fake {
        drop(self.cmds);
        self.thread.join().unwrap();
        assert!(
            self.results.try_recv().is_err(),
            "nothing more was delivered"
        );
        self.g6
    }
}

fn output_of(r: &ReadResult) -> Option<&str> {
    r.status.as_ref().ok().and_then(|s| s.output.as_deref())
}

#[test]
fn a_cli_switch_still_updates_the_window_without_an_external_notice() {
    let rig = Rig::new();
    rig.g6.g6().cli_target = Some(Headphones);
    rig.g6.jack(Headphones);
    let r = rig.next();
    assert_eq!(r.outside, Some(Headphones));
    assert!(!r.outside_mdmix);
    rig.g6.jack(Speakers);
    assert!(rig.next().outside_mdmix);
    rig.close();
}

/// #31: the headphones are unplugged and plugged in again, and nobody touches the window.
#[test]
fn the_g6_switching_by_itself_is_noticed_and_read_whole() {
    let rig = Rig::new();
    for to in [Headphones, Speakers] {
        rig.g6.jack(to);
        let r = rig.next();
        assert_eq!(r.outside, Some(to));
        assert_eq!(output_of(&r), Some(to.name()));
        assert!(!r.user && r.writes.is_empty());
    }
    // read once each, then it agrees again
    rig.queries(3);
    let g6 = rig.close();
    let g = g6.g6();
    assert_eq!(g.reads, 3);
    assert_eq!(g.sent, 0, "nothing is written to the G6 for it");
    assert_eq!(
        g.memory,
        [
            "found on Speakers",
            "found on Headphones",
            "found on Speakers"
        ]
    );
}

#[test]
fn a_switch_during_a_lighting_effect_is_noticed_between_its_frames() {
    let rig = Rig::new();
    let presents = {
        rig.cmds
            .send(Cmd::Effect(EffectRun {
                effect: Effect::Cycle,
                period: 6.0,
                rgb: None,
                restore: [0, 0, 0],
            }))
            .unwrap();
        let t = Instant::now();
        while rig.g6.g6().frames == 0 {
            assert!(t.elapsed() < LONG);
            thread::sleep(Duration::from_millis(1));
        }
        rig.g6.g6().presents
    };
    rig.g6.jack(Headphones);
    let r = rig.next();
    assert_eq!(r.outside, Some(Headphones));
    assert_eq!(r.effect_ended, None);
    // the effect goes on, and the G6 isn't looked for while it does: a frame would fail
    let frames = rig.g6.g6().frames;
    rig.queries(3);
    assert!(rig.g6.g6().frames > frames);
    assert_eq!(rig.g6.g6().presents, presents);
    rig.cmds.send(Cmd::StopEffect { restore: false }).unwrap();
    rig.close();
}

#[test]
fn no_answer_is_neither_a_switch_nor_an_unplug() {
    let rig = Rig::new();
    rig.g6.g6().silent = true;
    rig.g6.jack(Headphones);
    rig.queries(4);
    assert!(rig.results.try_recv().is_err());
    assert_eq!(rig.g6.g6().reads, 1);
    // it answers again: then it is read
    rig.g6.g6().silent = false;
    assert_eq!(rig.next().outside, Some(Headphones));
    rig.close();
}

#[test]
fn one_wrong_answer_is_not_believed() {
    let rig = Rig::new();
    rig.g6.g6().answers.push_back(Some(Headphones));
    rig.queries(4);
    let g6 = rig.close();
    assert_eq!(g6.g6().reads, 1);
}

/// The G6 is listed no more often than before the watch: its query doesn't enumerate.
#[test]
fn the_watch_does_not_look_for_the_g6_more_often() {
    let rig = Rig::new();
    let from = Instant::now();
    rig.queries(20);
    let looked = rig.g6.g6().presents;
    let most = from.elapsed().as_millis() / PRESENCE_EVERY.as_millis() + 2;
    assert!(looked as u128 <= most, "{looked} of at most {most}");
    rig.close();
}

/// Our own switch is no outside one, and the memory hears of it from the switch alone. One the G6 makes only after
/// the window gave it up is noticed, and then the memory's fresh entry of the output left is not called stale.
#[test]
fn our_own_switch_is_not_outside_and_a_late_one_is_noticed() {
    let switch = || {
        Cmd::Write(Write {
            setting: Setting::Output,
            val: Val::Int(1),
            target: Target::Hid(Action::SetOutput(Headphones)),
            on: None,
        })
    };
    let rig = Rig::new();
    rig.cmds.send(switch()).unwrap();
    let r = rig.next();
    assert_eq!((r.outside, output_of(&r)), (None, Some("Headphones")));
    rig.queries(3);
    let g6 = rig.close();
    assert_eq!(g6.g6().memory, ["found on Speakers", "sent"]);
    assert_eq!(
        g6.g6().reads,
        3,
        "before the switch, after it, and the first"
    );

    let rig = Rig::new();
    rig.g6.g6().lag = 1;
    rig.cmds.send(switch()).unwrap();
    let r = rig.next();
    assert_eq!((r.outside, output_of(&r)), (None, Some("Speakers")));
    rig.g6.jack(Headphones);
    let r = rig.next();
    assert_eq!(
        (r.outside, output_of(&r)),
        (Some(Headphones), Some("Headphones"))
    );
    let g6 = rig.close();
    assert_eq!(
        g6.g6().memory,
        ["found on Speakers", "unsure", "found on Headphones"]
    );
}

/// A read right after a write can show the wrong output: it moves nothing until a read of its own agrees.
#[test]
fn a_read_after_a_write_does_not_settle_another_output() {
    let mut dev = Fake::new();
    let told = |d: &Fake| d.g6().memory.len();
    let mut k = Known::default();
    assert_eq!(k.note(&mut dev, Speakers, true), None);
    assert_eq!(told(&dev), 0);
    assert_eq!(k.note(&mut dev, Speakers, false), None, "the first read");
    assert_eq!(told(&dev), 1);
    k.seen = Some(Speakers);
    assert!(k.agrees(Speakers));
    // the read-back of a write shows the other output: not believed, so the watch asks for a read
    k.seen = Some(Headphones);
    assert_eq!(k.note(&mut dev, Headphones, true), None);
    assert_eq!(told(&dev), 1);
    assert!(!k.agrees(Headphones) && !k.agrees(Speakers));
    assert_eq!(
        k.note(&mut dev, Headphones, false),
        Some((Headphones, true))
    );
    assert_eq!(told(&dev), 2);
    // after an unconfirmed switch the memory hears nothing until the output left is written to
    k.switch_unsure();
    assert_eq!(k.note(&mut dev, Headphones, false), None);
    assert_eq!(told(&dev), 2);
    assert_eq!(k.note(&mut dev, Headphones, true), None);
    assert_eq!(told(&dev), 3);
    assert_eq!(k.note(&mut dev, Headphones, true), None);
    assert_eq!(told(&dev), 3);
}

#[test]
fn answers_that_never_agree_stop_asking_for_reads() {
    let start = Instant::now();
    let known = Known {
        seen: Some(Speakers),
        settled: Some(Speakers),
        told: true,
        there: Some(true),
        quiet: Quiet::default(),
    };
    let mut w = Watch::new(start);
    let mut ask = |at: Instant| {
        // heard twice, as the loop does
        w.heard_at(Some(Headphones), &known, at);
        assert_eq!(w.next, at + WATCH_CONFIRM);
        w.heard_at(Some(Headphones), &known, at)
    };
    for _ in 0..READS_MAX {
        assert!(ask(start));
    }
    assert!(!ask(start));
    assert!(!ask(start + READS_SPAN / 2));
    // later it may again
    assert!(ask(start + READS_SPAN));
}
