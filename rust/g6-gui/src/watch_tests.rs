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
    /// A read is asked for as the next of `answers` is given.
    ask: Option<Sender<Cmd>>,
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
    clock: Option<Instant>,
    flip_after: Option<usize>,
    pauses: Vec<Duration>,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<G6>>);

impl Fake {
    fn new() -> Fake {
        Fake(Arc::new(Mutex::new(G6 {
            output: Speakers,
            answers: VecDeque::new(),
            ask: None,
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
            clock: None,
            flip_after: None,
            pauses: Vec::new(),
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
        if let Some(at) = &mut g.clock {
            *at += Duration::from_millis(34);
        }
        if g.flip_after == Some(g.sent) {
            g.output = Headphones;
        }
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
        let Some(answer) = g.answers.pop_front() else {
            return Some(o);
        };
        if let Some(tx) = g.ask.take() {
            tx.send(Cmd::Read { user: false }).unwrap();
        }
        answer
    }
    fn output_clock(&self) -> Instant {
        self.g6().clock.unwrap_or_else(Instant::now)
    }
    fn output_pause(&mut self, delay: Duration) {
        let mut g = self.g6();
        if let Some(at) = &mut g.clock {
            *at += delay;
            g.pauses.push(delay);
        } else {
            drop(g);
            crate::worker::pause(self, delay);
        }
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
fn grouped_output_checks_retry_silence_and_refresh_without_querying_every_write() {
    for (answers, flip_after, sent, queries) in [
        (vec![None, Some(Headphones)], None, 0, 2),
        (vec![Some(Headphones), None], None, 0, 2),
        (vec![], Some(3), 3, 3),
        (
            vec![Some(Speakers), Some(Headphones), Some(Speakers)],
            None,
            10,
            5,
        ),
        (vec![None, None], None, 10, 2),
    ] {
        let mut g6 = Fake::new();
        {
            let mut g = g6.g6();
            g.clock = Some(Instant::now());
            g.answers = answers.into();
            g.flip_after = flip_after;
        }
        let mut known = Known {
            seen: Some(Speakers),
            ..Known::default()
        };
        let q = crate::worker::Queue {
            writes: (0..10)
                .map(|i| Write {
                    setting: if i == 3 {
                        Setting::ScoutMode
                    } else {
                        Setting::EqBand(i)
                    },
                    val: if i == 3 { Val::On(true) } else { Val::Int(10) },
                    target: Target::Hid(if i == 3 {
                        Action::ModeSwitch(g6_proto::model::ModeSwitch::ScoutMode, true)
                    } else {
                        Action::Eq(true)
                    }),
                    on: (i != 3 || crate::desk::per_output(Setting::ScoutMode)).then_some(Speakers),
                })
                .collect(),
            ..Default::default()
        };
        crate::worker::serve_parts_seen(&mut g6, q, &mut known, &mut |_| {});
        let g = g6.g6();
        assert_eq!(g.sent, sent);
        assert_eq!(g.queries, queries);
        if flip_after.is_some() {
            assert_eq!(g.pauses, [WATCH_CONFIRM]);
        }
    }
}

#[test]
fn a_cli_switch_still_updates_the_window_without_an_external_notice() {
    let mut g6 = Fake::new();
    let mut known = Known::default();
    let mut read = |g6: &mut Fake| {
        let mut result = None;
        let mut q = crate::worker::Queue::default();
        q.add(Cmd::Read { user: false });
        crate::worker::serve_parts_seen(g6, q, &mut known, &mut |r| result = Some(r));
        result.unwrap()
    };
    read(&mut g6);
    g6.g6().cli_target = Some(Headphones);
    g6.jack(Headphones);
    let r = read(&mut g6);
    assert_eq!(r.outside, Some(Headphones));
    assert!(!r.outside_mdmix);
    g6.jack(Speakers);
    assert!(read(&mut g6).outside_mdmix);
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
    let (from, before) = (Instant::now(), rig.g6.g6().presents);
    rig.queries(20);
    let looked = rig.g6.g6().presents - before;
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
        sent_at: None,
        test_time: None,
        confirmed: None,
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

/// #31: an EQ edit made right after the G6 switched itself, before the watch has seen it.
#[test]
fn a_write_for_the_output_just_left_is_not_sent() {
    let eq = |on| {
        let mut q = crate::worker::Queue::default();
        q.add(Cmd::Write(Write {
            setting: Setting::Eq,
            val: Val::On(true),
            target: Target::Hid(Action::Eq(true)),
            on: Some(on),
        }));
        q
    };
    let turn = |g6: &Fake, known: &mut Known, q| {
        let mut out = Vec::new();
        crate::worker::serve_parts_seen(&mut g6.clone(), q, known, &mut |r| out.push(r));
        out.remove(0)
    };
    let read = || crate::worker::Queue {
        read: true,
        ..Default::default()
    };
    let g6 = Fake::new();
    let mut known = Known::default();
    turn(&g6, &mut known, read());
    g6.jack(Headphones);
    let r = turn(&g6, &mut known, eq(Speakers));
    assert_eq!(g6.g6().sent, 0);
    assert_eq!(
        r.writes[0].result,
        Err("not sent: the G6 reports Headphones".into())
    );
    assert_eq!(known.seen, Some(Headphones));
    assert_eq!(r.outside, Some(Headphones), "and the switch is noticed");
    // one for the output in use goes, whatever was last read
    known.seen = Some(Speakers);
    turn(&g6, &mut known, eq(Headphones));
    assert_eq!(g6.g6().sent, 1);
    // one wrong answer, or none, stops nothing
    g6.g6().answers.push_back(Some(Speakers));
    turn(&g6, &mut known, eq(Headphones));
    assert_eq!(g6.g6().sent, 2);
    g6.g6().silent = true;
    turn(&g6, &mut known, eq(Headphones));
    assert_eq!(g6.g6().sent, 3);
}

/// A read in a turn of its own right after a write can be wrong too.
#[test]
fn a_read_soon_after_a_write_is_no_outside_switch() {
    let mut dev = Fake::new();
    let at = Instant::now();
    let mut k = Known {
        test_time: Some(at),
        ..Known::default()
    };
    k.note(&mut dev, Speakers, false);
    k.sent(at);
    assert_eq!(k.note(&mut dev, Headphones, false), None);
    // unless the G6 named that output twice right before
    k.confirmed = Some(Headphones);
    assert_eq!(
        k.note(&mut dev, Headphones, false),
        Some((Headphones, true))
    );
    k.confirmed = None;
    k.test_time = Some(at + AFTER_WRITE);
    assert_eq!(k.note(&mut dev, Speakers, false), Some((Speakers, true)));
}

/// An answer from before a turn doesn't stand for the one after it.
#[test]
fn a_turn_makes_the_watch_start_over() {
    let now = Instant::now();
    let known = Known {
        seen: Some(Speakers),
        settled: Some(Speakers),
        ..Known::default()
    };
    let mut w = Watch::new(now);
    assert!(!w.heard_at(Some(Headphones), &known, now));
    w.rest(now);
    assert_eq!(w.next, now + WATCH_EVERY);
    assert!(!w.heard_at(Some(Headphones), &known, now), "heard once");
    assert!(w.heard_at(Some(Headphones), &known, now));

    // and the loop does start it over: one wrong answer on either side of a command's turn are not two in a row
    let rig = Rig::new();
    {
        let mut g = rig.g6.g6();
        g.answers = [Some(Headphones), Some(Headphones)].into();
        g.ask = Some(rig.cmds.clone());
    }
    rig.next();
    rig.queries(3);
    let g6 = rig.close();
    assert_eq!(g6.g6().reads, 2, "the first and the one asked for");
}
