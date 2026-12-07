//! The device worker: a thread that owns the HID handle, sends writes and reads the whole status back.
//!
//! A status read is up to 55 queries, and each one waits up to 500 ms for an answer, so it never runs on the UI
//! thread. Commands that pile up while one runs are merged ([`Queue`]): reads are one read, and a newer write for a
//! setting replaces the one still waiting. Every turn of the loop sends the waiting writes in order, then reads the
//! whole status (and the mixer from Windows, `g6_osaudio::read_mixer`), and hands back one [`ReadResult`]. The mixer
//! read stays on this thread because its COM apartment does.
//!
//! A write goes out as the reports `Action::batches` builds, the ones the CLI sends for the same flag, written the way
//! the CLI's HID transport writes them (open, non-blocking, each report then one read of its answer, close); a
//! Windows mixer write goes to `g6_osaudio` on this same thread (`Core Audio`). A batch for USB Audio Control is
//! refused: the Rust port has no USB Audio Control writes, and the window never asks for one.
//!
//! A lighting effect (Pulsate, Cycle, Music) is streamed here too, never on the UI thread: one frame's reports every
//! `FRAME_INTERVAL_S` on a handle held open between frames, the way the CLI's `--lighting-effect` streams them, with
//! [`Effector`] working the frame out from the effect, the clock and, for Music, the meter's playback [`Peak`]. The
//! command that starts an effect is not a write: it is applied before that turn's writes, and it on its own causes no
//! status read. Frames cause none either. Stopping the effect, or closing the window while it runs, puts the static
//! colour back as the CLI does when its stream ends (`static_colour`); a frame that fails (the G6 went away)
//! ends the effect and comes back as one [`ReadResult`] carrying `effect_ended`.

use std::ffi::CString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use g6_device::{DeviceError, Handle, Hid, Lookup, STATUS_NOT_FOUND};
use g6_proto::commands::colour_frame;
use g6_proto::effects::{
    Effect, FRAME_INTERVAL_S, LevelFollower, MUSIC_FLOOR_DB, Rgb, effect_frame, level_to_brightness,
};
use g6_proto::memory::OutputSettings;
use g6_proto::model::Output;
use g6_proto::plan::{Action, Host};
use g6_proto::status::DeviceStatus;
use g6_proto::wire::{Batch, HidReport, ProtoError};

use crate::intent::{OsWrite, Setting, Target, Val, rgb_val};
use crate::model::MixerView;

/// One write: the setting, its value and the target that writes it (HID reports or a Windows mixer value).
#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub setting: Setting,
    pub val: Val,
    pub target: Target,
}

/// What the UI asks of the worker.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// Look for the G6 and read the whole status. `user` says a person asked for it.
    Read { user: bool },
    /// Send this, then read the status back.
    Write(Write),
    /// Start a lighting effect, or replace the one running. Frames go out at `FRAME_INTERVAL_S` with no status read.
    Effect(EffectRun),
    /// Stop the running effect (nothing when none runs). `restore` sends the run's `restore` colour as the CLI does
    /// at the end of `--lighting-effect` (`static_colour`); false when the window sends a colour or
    /// `--lighting-disable` right after.
    StopEffect { restore: bool },
}

/// A lighting effect as the CLI's `--lighting-effect` streams it: `effect_frame(effect, t, period, rgb, level)`
/// turned into `colour_frame` reports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectRun {
    pub effect: Effect,
    /// Seconds per round (`Effect::default_period` unless the window offers another).
    pub period: f64,
    /// Pulsate's colour (red when `None`); Music's fixed colour, or `None` to cycle the wheel. Cycle ignores it.
    pub rgb: Option<Rgb>,
    /// The static colour put back when the effect is stopped with `restore`, or when the window closes.
    pub restore: [u8; 3],
}

/// The playback peak (0..1, linear: the louder of left and right) the meter thread last read, shared with the
/// worker for the Music effect. 0 when the meter is stopped or can't be opened.
#[derive(Clone, Debug, Default)]
pub struct Peak(Arc<AtomicU32>);

impl Peak {
    pub fn set(&self, peak: f32) {
        self.0.store(peak.to_bits(), Ordering::Relaxed);
    }
    pub fn get(&self) -> f64 {
        f64::from(f32::from_bits(self.0.load(Ordering::Relaxed)))
    }
}

/// How one write went: sent, or why not.
#[derive(Clone, Debug, PartialEq)]
pub struct WriteOutcome {
    pub setting: Setting,
    pub val: Val,
    pub result: Result<(), String>,
}

/// What a turn of the worker gave: the writes it sent, then the status read after them (or why there isn't one), and
/// the mixer when Windows gave one.
#[derive(Debug)]
pub struct ReadResult {
    /// A person asked for this read (or for one that was merged into it), so the result is announced.
    pub user: bool,
    pub status: Result<DeviceStatus, String>,
    pub mixer: Option<MixerView>,
    pub writes: Vec<WriteOutcome>,
    /// The effect stopped by itself (a frame failed: the G6 went away), and why. The window drops its effect.
    pub effect_ended: Option<String>,
}

/// The commands of one turn, merged.
#[derive(Debug, Default, PartialEq)]
pub struct Queue {
    pub writes: Vec<Write>,
    /// A read was asked for (by a person, or by the window's own refresh).
    pub read: bool,
    pub user: bool,
    /// The effect to start or stop, when one came in. Not a write: the loop applies it before this turn's writes.
    pub effect: Option<EffectChange>,
}

/// What a turn does with the running lighting effect. Unlike a write these don't merge to one value: the last one
/// asked for wins, so "start a colour then stop the effect" ends with the effect stopped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectChange {
    /// Start this effect, replacing the one running (whose colour is not put back).
    Start(EffectRun),
    /// Stop the running effect, putting the run's `restore` colour back when asked to.
    Stop { restore: bool },
}

impl Queue {
    /// A newer write for a setting replaces the waiting one and goes to the end, so the writes keep the order the user
    /// made them in (SBX and Scout Mode switch each other off: the last one asked for wins).
    pub fn add(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Read { user } => {
                self.read = true;
                self.user |= user;
            }
            Cmd::Write(w) => {
                self.writes.retain(|x| x.setting != w.setting);
                self.writes.push(w);
            }
            Cmd::Effect(run) => self.effect = Some(EffectChange::Start(run)),
            Cmd::StopEffect { restore } => self.effect = Some(EffectChange::Stop { restore }),
        }
    }
}

/// The G6 as the worker uses it; the real one is HID, the tests' a fake that records.
pub trait Device {
    /// Writes the reports of `w`, in order.
    fn send(&mut self, w: &Write, reports: &[HidReport]) -> Result<(), String>;
    /// Writes a Windows mixer value for `w` through Core Audio.
    fn os_write(&mut self, w: &Write, os: &OsWrite) -> Result<(), String>;
    fn read(&mut self) -> Result<DeviceStatus, String>;
    fn mixer(&mut self) -> Option<MixerView>;
    /// Writes one effect frame's reports on a handle held open between frames (the CLI's `hold_hid_open`).
    fn frame(&mut self, reports: &[HidReport]) -> Result<(), String>;
    /// Lets the held handle go (the CLI's `end_hid_hold`).
    fn end_frames(&mut self);
    /// Takes the output in use's SBX switches and EQ from `before` (the read just made) and gives back what was
    /// kept for `target`, for the output switch to write back (`g6_proto::memory`). A device that keeps nothing,
    /// like the tests' fakes, gives nothing back and the switch goes alone.
    fn output_memory(&mut self, before: &DeviceStatus, target: Output) -> Option<OutputSettings> {
        let _ = (before, target);
        None
    }
    /// Whether the last read put off probing a format list: the worker reads again once that read was delivered.
    fn formats_put_off(&mut self) -> bool {
        false
    }
    /// After an output switch: whether it went out, so the memory from [`Device::output_memory`] is written (or
    /// dropped).
    fn switch_sent(&mut self, sent: bool) {
        let _ = sent;
    }
}

/// The window has no toggle and names the output of every preset, so neither question is asked; an output switch
/// writes back what the worker found kept for the output it goes to.
struct NoHost(Before);

/// What the worker read before a write that needs it.
#[derive(Default)]
struct Before {
    /// For an output switch: what to write back on the output switched to.
    restore: Option<OutputSettings>,
    /// For S/PDIF-out Direct going on: whether Direct mode was on.
    direct_on: Option<bool>,
}

impl Host for NoHost {
    fn output_restore(&mut self, _target: Output) -> Result<Option<OutputSettings>, ProtoError> {
        Ok(self.0.restore.take())
    }
    fn direct_mode_on(&mut self) -> Result<Option<bool>, ProtoError> {
        Ok(self.0.direct_on)
    }

    fn toggle_target(&mut self) -> Result<Output, ProtoError> {
        Err(ProtoError("The window has no output toggle.".into()))
    }
    fn current_output(&mut self) -> Output {
        Output::Headphones
    }
}

/// The reports of a write, as the CLI builds them. Only HID: there is no USB Audio Control write in the Rust port.
pub fn reports_of(action: &Action) -> Result<Vec<HidReport>, String> {
    reports_with(action, Before::default())
}

/// [`reports_of`], with what the G6 was read to hold before the write.
fn reports_with(action: &Action, before: Before) -> Result<Vec<HidReport>, String> {
    let mut out = Vec::new();
    for b in action.batches(&mut NoHost(before)).map_err(|e| e.0)? {
        match b {
            Batch::Hid(r) => out.extend(r),
            Batch::Usb(_) => {
                return Err(
                    "USB Audio Control isn't built in the Rust port; only HID settings can be written."
                        .into(),
                );
            }
        }
    }
    Ok(out)
}

/// The read some writes need first: an output switch keeps the settings of the output it leaves and writes back
/// those kept for the one it enters; S/PDIF-out Direct going on turns Direct mode off when it was on.
///
/// The output being left is taken from reads made here, never from the window's model or a read-back merged with a
/// write. After an earlier write in the same turn the G6 may still be settling and answer the output wrongly, so it
/// is read twice, and a third time when the two disagree; the last read is the one used.
fn read_before(dev: &mut dyn Device, action: &Action, after_write: bool) -> Before {
    match action {
        Action::SetOutput(to) => {
            let mut s = dev.read().ok();
            if after_write {
                let again = dev.read().ok();
                let differs = again.as_ref().map(|x| &x.output) != s.as_ref().map(|x| &x.output);
                s = if differs { dev.read().ok() } else { again };
            }
            Before {
                restore: s.and_then(|s| dev.output_memory(&s, *to)),
                direct_on: None,
            }
        }
        Action::SpdifOutDirectMode(true) => Before {
            restore: None,
            direct_on: dev.read().ok().and_then(|s| s.direct_mode),
        },
        _ => Before::default(),
    }
}

/// One turn: the writes in order, then the status read.
pub fn serve(dev: &mut dyn Device, q: &Queue) -> ReadResult {
    let mut wrote = false;
    let writes = q
        .writes
        .iter()
        .map(|w| WriteOutcome {
            setting: w.setting,
            val: w.val,
            result: match &w.target {
                Target::Hid(action) => {
                    let before = read_before(dev, action, wrote);
                    wrote = true;
                    let result = reports_with(action, before).and_then(|r| dev.send(w, &r));
                    if matches!(action, Action::SetOutput(_)) {
                        dev.switch_sent(result.is_ok());
                    }
                    result
                }
                Target::Os(os) => dev.os_write(w, os),
            },
        })
        .collect::<Vec<_>>();
    let mut status = dev.read();
    // Right after a write, an output switch above all, the G6 can leave a query unanswered while it settles. A
    // read-back without the output is read again, a little later, a few times.
    if !writes.is_empty() {
        for _ in 0..SETTLE_TRIES {
            if !matches!(&status, Ok(s) if s.output.is_none()) {
                break;
            }
            thread::sleep(SETTLE_GAP);
            status = dev.read();
        }
    }
    ReadResult {
        user: q.user,
        status,
        mixer: dev.mixer(),
        writes,
        effect_ended: None,
    }
}

/// How often, and how far apart, a read-back that came without the output is read again.
const SETTLE_TRIES: usize = 3;
#[cfg(not(test))]
const SETTLE_GAP: Duration = Duration::from_millis(400);
#[cfg(test)]
const SETTLE_GAP: Duration = Duration::from_millis(1);

/// One running lighting effect: the frame timing and, for Music, the level follower, so a frame's reports can be
/// worked out from a clock reading and a peak alone.
pub struct Effector {
    run: EffectRun,
    /// The clock reading the effect started at: frames are due at `start + n * FRAME_INTERVAL_S`.
    start: Instant,
    /// Music's light level, which rises with the peak at once and falls off after it.
    follower: LevelFollower,
    /// The index of the next frame.
    frames: u64,
}

impl Effector {
    /// Starts `run`, its first frame due at `start`.
    fn new(run: EffectRun, start: Instant) -> Effector {
        Effector {
            run,
            start,
            follower: LevelFollower::default(),
            frames: 0,
        }
    }

    /// `run` taking over from the effect running now. The same effect at another period carries on from where it was
    /// in its round (a Pulsate that is bright stays bright), so Faster and Slower don't restart it from dark: the
    /// start moves back by the time elapsed, scaled by the ratio of the periods. Any other run starts at `now`.
    fn replacing(old: &Effector, run: EffectRun, now: Instant) -> Effector {
        let mut e = Effector::new(run, now);
        if old.run.effect == run.effect && old.run.period > 0.0 && run.period > 0.0 {
            // Only the place in the current round carries over: a long run's whole elapsed time, scaled up, could
            // reach back past the clock's start.
            let elapsed = now.saturating_duration_since(old.start).as_secs_f64();
            let scaled = (elapsed / old.run.period).rem_euclid(1.0) * run.period;
            if let Some(start) = Duration::try_from_secs_f64(scaled)
                .ok()
                .and_then(|d| now.checked_sub(d))
            {
                e.start = start;
            }
        }
        e
    }

    /// When the next frame is due.
    fn next_due(&self) -> Instant {
        self.start + Duration::from_secs_f64(self.frames as f64 * FRAME_INTERVAL_S)
    }

    /// The reports of the frame due now, taken from `t` seconds after the start. A frame that comes late (a status
    /// read overran) skips the ones it missed rather than sending them back to back: the next is always due one
    /// interval after the frame `t` falls in.
    fn reports(&mut self, now: Instant, peak: f64) -> Result<Vec<HidReport>, String> {
        let t = now.saturating_duration_since(self.start).as_secs_f64();
        let index = (t / FRAME_INTERVAL_S).floor();
        if index.is_finite() && index >= 0.0 {
            self.frames = self.frames.max(index as u64);
        }
        self.frames += 1;
        let level = match self.run.effect {
            Effect::Music => Some(
                self.follower
                    .update(level_to_brightness(peak, MUSIC_FLOOR_DB), FRAME_INTERVAL_S),
            ),
            _ => None,
        };
        let (r, g, b, brightness) =
            effect_frame(self.run.effect, t, self.run.period, self.run.rgb, level)
                .map_err(|e| e.0)?;
        colour_frame(r.into(), g.into(), b.into(), brightness.into()).map_err(|e| e.0)
    }
}

/// What the loop waits for next.
enum Wake {
    /// A command came.
    Cmd(Cmd),
    /// The running effect's next frame is due now.
    Frame,
    /// The window closed: the sender is gone.
    HungUp,
}

/// Waits for the next command, or for the running effect's next frame, whichever comes first.
fn next_wake(rx: &Receiver<Cmd>, running: Option<&Effector>) -> Wake {
    let Some(e) = running else {
        return match rx.recv() {
            Ok(c) => Wake::Cmd(c),
            Err(_) => Wake::HungUp,
        };
    };
    // A command waiting is taken before a frame that is due: frames that keep running late (a slow write) must not
    // starve a stop, a write or the window closing.
    match rx.try_recv() {
        Ok(c) => return Wake::Cmd(c),
        Err(mpsc::TryRecvError::Disconnected) => return Wake::HungUp,
        Err(mpsc::TryRecvError::Empty) => {}
    }
    let due = e.next_due();
    let now = Instant::now();
    if due <= now {
        return Wake::Frame;
    }
    match rx.recv_timeout(due - now) {
        Ok(c) => Wake::Cmd(c),
        Err(RecvTimeoutError::Timeout) => Wake::Frame,
        Err(RecvTimeoutError::Disconnected) => Wake::HungUp,
    }
}

/// Puts a run's static colour back: the write the CLI makes when `--lighting-effect` ends.
fn put_back(dev: &mut dyn Device, rgb: [u8; 3]) {
    let action = Action::LightingRgb(rgb.map(i64::from));
    let Ok(reports) = reports_of(&action) else {
        return;
    };
    let w = Write {
        setting: Setting::Colour,
        val: rgb_val(rgb),
        target: Target::Hid(action),
    };
    let _ = dev.send(&w, &reports);
}

/// A frame that failed (the G6 went away): the effect stops without putting a colour back, and the window is told why,
/// with a fresh read so it also sees where the device now stands.
fn stop_without_restore(
    dev: &mut dyn Device,
    running: &mut Option<Effector>,
    deliver: &mut dyn FnMut(ReadResult),
    why: String,
) {
    *running = None;
    dev.end_frames();
    let q = Queue {
        read: true,
        ..Queue::default()
    };
    let mut r = serve(dev, &q);
    r.effect_ended = Some(format!("The lighting effect stopped: {why}"));
    deliver(r);
}

/// The worker thread: commands are merged into a turn and served, and between turns a running effect's frames go out,
/// one per interval, with no status read of their own.
fn run(dev: &mut dyn Device, rx: &Receiver<Cmd>, peak: &Peak, deliver: &mut dyn FnMut(ReadResult)) {
    let mut running: Option<Effector> = None;
    loop {
        match next_wake(rx, running.as_ref()) {
            Wake::HungUp => {
                // The window closed: a running effect puts its colour back before the thread leaves.
                if let Some(e) = running.take() {
                    dev.end_frames();
                    put_back(dev, e.run.restore);
                }
                return;
            }
            Wake::Frame => {
                let Some(e) = running.as_mut() else {
                    continue;
                };
                let reports = match e.reports(Instant::now(), peak.get()) {
                    Ok(r) => r,
                    Err(why) => {
                        stop_without_restore(dev, &mut running, deliver, why);
                        continue;
                    }
                };
                if let Err(err) = dev.frame(&reports) {
                    stop_without_restore(dev, &mut running, deliver, err);
                }
            }
            Wake::Cmd(first) => {
                let mut q = Queue::default();
                q.add(first);
                while let Ok(more) = rx.try_recv() {
                    q.add(more);
                }
                // An effect command is no write, and it is applied before the writes of this turn.
                match q.effect.take() {
                    None => {}
                    Some(EffectChange::Start(effect)) => {
                        let now = Instant::now();
                        running = match running.take() {
                            Some(old) => {
                                dev.end_frames();
                                Some(Effector::replacing(&old, effect, now))
                            }
                            None => Some(Effector::new(effect, now)),
                        };
                    }
                    Some(EffectChange::Stop { restore }) => {
                        if let Some(e) = running.take() {
                            dev.end_frames();
                            if restore {
                                put_back(dev, e.run.restore);
                            }
                        }
                    }
                }
                // Nothing to send and nothing to read: an effect command alone is answered by the frames.
                if q.writes.is_empty() && !q.read {
                    continue;
                }
                deliver(serve(dev, &q));
                // The first read lists the formats in use alone; their probe follows, in a read of its own.
                if dev.formats_put_off() {
                    let mut again = Queue::default();
                    again.add(Cmd::Read { user: false });
                    deliver(serve(dev, &again));
                }
            }
        }
    }
}

/// The UI end of the worker. The function given to `start` is called with every result, on the worker's thread; the
/// window uses it to wake its loop.
pub struct Worker {
    tx: Option<Sender<Cmd>>,
    /// Told once when the thread has finished, however it finished.
    done: Option<Receiver<()>>,
    /// Set by `stop`: a status read under way stops asking, so the thread gets to the hang-up (and the colour put
    /// back) without finishing the whole read first.
    leaving: Arc<AtomicBool>,
}

/// How long [`Worker::stop`] waits for the thread to put a colour back and leave.
const STOP_WAIT: Duration = Duration::from_secs(1);

impl Worker {
    /// `peak` is the meter thread's playback peak, read for the Music effect.
    pub fn start(peak: Peak, mut deliver: impl FnMut(ReadResult) + Send + 'static) -> Worker {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let (done_tx, done) = mpsc::channel::<()>();
        let leaving = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&leaving);
        let spawned = thread::Builder::new()
            .name("g6-device".into())
            .spawn(move || {
                // `hidapi` is set up on this thread and stays here.
                let mut dev = RealDevice {
                    hid: None,
                    held: None,
                    leaving: flag,
                    pending: None,
                    formats: Default::default(),
                    probe_ok: false,
                    probe_put_off: false,
                };
                run(&mut dev, &rx, &peak, &mut deliver);
                let _ = done_tx.send(());
            });
        if let Err(e) = spawned {
            crate::log::report(&format!("the device worker did not start: {e}"));
        }
        Worker {
            tx: Some(tx),
            done: Some(done),
            leaving,
        }
    }

    /// A worker with no thread behind it, for tests that must touch no device: the commands it is asked go to the
    /// returned receiver.
    #[cfg(test)]
    pub fn idle() -> (Worker, Receiver<Cmd>) {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let worker = Worker {
            tx: Some(tx),
            done: None,
            leaving: Arc::new(AtomicBool::new(false)),
        };
        (worker, rx)
    }

    /// Hands a command to the worker. False when the worker is gone.
    pub fn ask(&self, cmd: Cmd) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(cmd).is_ok())
    }

    /// Hangs up on the worker as the window closes. A running effect puts its `restore` colour back first; this
    /// waits a short, bounded time for that and never for a status read: one under way stops asking at its next query
    /// (each waits up to 500 ms), so the thread reaches the hang-up and puts the colour back promptly.
    pub fn stop(&mut self) {
        self.leaving.store(true, Ordering::SeqCst);
        self.tx = None;
        if let Some(done) = self.done.take() {
            let _ = done.recv_timeout(STOP_WAIT);
        }
    }
}

/// The G6 through `g6-device`.
struct RealDevice {
    hid: Option<Hid>,
    /// The handle an effect's frames go out on, held open between them (the CLI's `hold_hid_open`).
    held: Option<Handle>,
    /// `Worker::stop` was called: the window is closing.
    leaving: Arc<AtomicBool>,
    /// The output memory of the switch being sent, written once it went out.
    pending: Option<g6_device::PendingMemory>,
    /// The "Audio Quality" lists probed, by endpoint id.
    formats: g6_osaudio::FormatCache,
    /// A status has been delivered, so a list may now be probed (the first read goes out without waiting for it).
    probe_ok: bool,
    /// A read listed an endpoint's current format alone, its probe put off.
    probe_put_off: bool,
}

impl RealDevice {
    fn hid(&mut self) -> Result<&mut Hid, String> {
        if self.hid.is_none() {
            self.hid = Some(Hid::new().map_err(describe)?);
        }
        self.hid
            .as_mut()
            .ok_or_else(|| "HID is not available.".into())
    }

    /// The path of the G6's HID interface.
    fn path(&mut self) -> Result<CString, String> {
        match self.hid()?.lookup().map_err(describe)? {
            Lookup::Found(path) => Ok(path),
            Lookup::NoInterface => Err(STATUS_NOT_FOUND.into()),
            Lookup::NoDevice => Err(NO_DEVICE.into()),
        }
    }
}

/// One report, then one read of its answer, as the CLI's `write_reports` does.
fn write_reports(d: &Handle, reports: &[HidReport]) -> Result<(), DeviceError> {
    for r in reports {
        d.write_report(r)?;
        d.read()?;
    }
    Ok(())
}

impl Device for RealDevice {
    fn send(&mut self, _w: &Write, reports: &[HidReport]) -> Result<(), String> {
        let fail = |e: DeviceError| format!("The G6 did not take the write: {e}");
        // A running effect's handle is open already: the write goes out on it, as the CLI's `send_hid` does.
        if let Some(d) = self.held.as_ref() {
            let sent = write_reports(d, reports);
            if sent.is_err() {
                self.held = None;
            }
            return sent.map_err(fail);
        }
        let path = self.path()?;
        let d = self.hid()?.open(&path).map_err(fail)?;
        d.set_nonblocking().map_err(fail)?;
        write_reports(&d, reports).map_err(fail)
    }

    fn output_memory(&mut self, before: &DeviceStatus, target: Output) -> Option<OutputSettings> {
        let path = g6_device::output_memory_path()?;
        let (restore, pending) = g6_device::switch_output_memory(&path, before, target);
        self.pending = Some(pending);
        restore
    }

    fn switch_sent(&mut self, sent: bool) {
        let pending = self.pending.take();
        if let (true, Some(p)) = (sent, pending)
            && let Err(e) = p.commit()
        {
            eprintln!("g6-gui: output settings not saved: {e}");
        }
    }

    fn read(&mut self) -> Result<DeviceStatus, String> {
        let path = self.path()?;
        let leaving = Arc::clone(&self.leaving);
        status_of(
            self.hid()?
                .read_status_unless(&path, || leaving.load(Ordering::SeqCst)),
        )
    }

    fn os_write(&mut self, _w: &Write, os: &OsWrite) -> Result<(), String> {
        match os {
            OsWrite::EndpointVolume {
                flow,
                endpoint,
                percent,
            } => g6_osaudio::set_endpoint_volume(*flow, endpoint.as_deref(), *percent),
            OsWrite::EndpointMute {
                flow,
                endpoint,
                muted,
            } => g6_osaudio::set_endpoint_mute(*flow, endpoint.as_deref(), *muted),
            OsWrite::MonitoringMute { strip, muted } => {
                g6_osaudio::set_monitoring_mute(strip, *muted)
            }
            OsWrite::MonitoringLevel { strip, db } => g6_osaudio::set_monitoring_level(strip, *db),
            OsWrite::DeviceFormat {
                flow,
                endpoint,
                format,
            } => g6_osaudio::set_device_format(*flow, endpoint.as_deref(), *format),
            OsWrite::SpeakerSetup(setup) => g6_osaudio::settings::set_speaker_setup(*setup),
            OsWrite::Balance {
                flow,
                endpoint,
                balance,
            } => g6_osaudio::settings::set_balance(*flow, endpoint.as_deref(), *balance),
            OsWrite::DefaultEndpoint {
                flow,
                endpoint,
                role,
            } => g6_osaudio::settings::set_default_endpoint_of(*flow, endpoint.as_deref(), *role),
        }
    }

    fn formats_put_off(&mut self) -> bool {
        std::mem::take(&mut self.probe_put_off)
    }

    fn mixer(&mut self) -> Option<MixerView> {
        let Some(mut v) = g6_osaudio::read_mixer().as_ref().map(MixerView::from_os) else {
            // Gone (or Core Audio failing): the lists are probed again when it is back.
            self.formats.clear();
            return None;
        };
        let probe = self.probe_ok;
        let cache = &mut self.formats;
        v.playback_format =
            g6_osaudio::read_formats(g6_osaudio::Flow::Playback, None, cache, probe);
        for i in crate::model::QUALITY_INPUTS {
            let name = crate::model::RECORDING[usize::from(i)];
            v.recording_formats[usize::from(i)] =
                g6_osaudio::read_formats(g6_osaudio::Flow::Recording, Some(name), cache, probe);
        }
        let put_off = std::iter::once(&v.playback_format)
            .chain(&v.recording_formats)
            .flatten()
            .any(|f| f.probe == g6_osaudio::Probe::NotYet);
        self.probe_put_off = put_off && !probe;
        self.probe_ok = true;
        if let Some(os) = g6_osaudio::settings::read_settings() {
            v = v.with_settings(&os);
        }
        Some(v)
    }

    fn frame(&mut self, reports: &[HidReport]) -> Result<(), String> {
        let fail = |e: DeviceError| format!("The G6 did not take the lighting frame: {e}");
        if self.held.is_none() {
            let path = self.path()?;
            let d = self.hid()?.open(&path).map_err(fail)?;
            d.set_nonblocking().map_err(fail)?;
            self.held = Some(d);
        }
        let Some(d) = self.held.as_ref() else {
            return Err("HID is not available.".into());
        };
        let written = write_reports(d, reports);
        // A handle that failed is not trusted for the next frame: it is opened again for that one.
        if written.is_err() {
            self.held = None;
        }
        written.map_err(fail)
    }

    fn end_frames(&mut self) {
        self.held = None;
    }
}

const NO_DEVICE: &str = "No G6 could be found. Is it connected to this computer?";

/// A read where nothing answered is not a status: the G6 was found but said nothing.
pub fn status_of(s: DeviceStatus) -> Result<DeviceStatus, String> {
    if s.firmware.is_none() && s.output.is_none() && s.sbx.is_none() {
        Err("The G6 was found but did not answer.".into())
    } else {
        Ok(s)
    }
}

fn describe(e: DeviceError) -> String {
    format!("The G6 could not be read: {e}")
}

#[cfg(test)]
mod tests {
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
            let mut s = sample::live_status();
            if self.wrong_reads > 0 {
                self.wrong_reads -= 1;
                s.output = Some("Headphones".into());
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
        fn output_memory(
            &mut self,
            before: &DeviceStatus,
            target: Output,
        ) -> Option<OutputSettings> {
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
        };
        let mut q = Queue::default();
        q.add(Cmd::Write(Write {
            setting: Setting::SpdifDirect,
            val: Val::On(true),
            target: Target::Hid(Action::SpdifOutDirectMode(true)),
        }));
        serve(&mut dev, &q);
        let mut want = g6_proto::commands::spdif_direct(true);
        want.extend(g6_proto::commands::direct_mode(false));
        assert_eq!(dev.sent, want);
    }

    #[test]
    fn an_output_switch_writes_back_what_was_kept_for_the_output() {
        let mut dev = Remembers {
            sent: Vec::new(),
            asked: None,
            wrong_reads: 0,
        };
        let mut q = Queue::default();
        q.add(Cmd::Write(Write {
            setting: Setting::Output,
            val: Val::Int(1),
            target: Target::Hid(Action::SetOutput(Output::Headphones)),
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
    fn after_another_write_the_output_left_is_read_again_until_two_reads_agree() {
        assert_eq!(sample::live_status().output.as_deref(), Some("Speakers"));
        let mut dev = Remembers {
            sent: Vec::new(),
            asked: None,
            // The first read before the switch answers wrongly.
            wrong_reads: 1,
        };
        let mut q = Queue::default();
        q.add(Cmd::Write(Write {
            setting: Setting::Eq,
            val: Val::On(true),
            target: Target::Hid(Action::Eq(true)),
        }));
        q.add(Cmd::Write(Write {
            setting: Setting::Output,
            val: Val::Int(1),
            target: Target::Hid(Action::SetOutput(Output::Headphones)),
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
            let level =
                follower.update(level_to_brightness(peak, MUSIC_FLOOR_DB), FRAME_INTERVAL_S);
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
        let late = Effector::new(cycle(), Instant::now() - Duration::from_secs(1));
        tx.send(Cmd::StopEffect { restore: true }).unwrap();
        assert!(matches!(
            next_wake(&rx, Some(&late)),
            Wake::Cmd(Cmd::StopEffect { restore: true })
        ));
        assert!(matches!(next_wake(&rx, Some(&late)), Wake::Frame));
        drop(tx);
        assert!(matches!(next_wake(&rx, Some(&late)), Wake::HungUp));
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
}
