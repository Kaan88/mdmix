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
//!
//! Between turns the worker looks for two things the G6 does on its own: whether it is still plugged in (by
//! enumeration, every [`PRESENCE_EVERY`] while no effect runs; a frame fails when it goes during one) and whether its
//! output was switched outside the window (`watch`: one query about every second, effect or not).
//!
//! An output switch goes out with the G6's playback muted, when the person wants that (`quiet`).

use std::collections::VecDeque;
use std::ffi::CString;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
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
use crate::quiet::Quiet;
use crate::watch::{Known, WATCH_EVERY, Watch};

/// One write: the setting, its value and the target that writes it (HID reports or a Windows mixer value).
#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub setting: Setting,
    pub val: Val,
    pub target: Target,
    /// For a setting the G6 keeps per output: the output the window meant it for. The worker refuses it unsent
    /// while its last read shows the G6 on the other output.
    pub on: Option<Output>,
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
    /// The write went out, but a step after it failed: Linux's ALSA clock source after a Direct mode change. Said as
    /// it is, apart from the write's own result (which settles through the read-back).
    pub follow_up: Option<String>,
    /// The G6 did not confirm the Direct mode it was sent, so the clock source was left alone: read again in a turn
    /// of its own, whose heal sets it once Direct mode reads back.
    pub recheck: bool,
}

impl WriteOutcome {
    /// The worker refused it: nothing of it reached the G6. (One that failed may have, in part.)
    pub fn unsent(&self) -> bool {
        self.result
            .as_ref()
            .is_err_and(|e| e.starts_with("not sent: "))
    }
}

/// What a turn of the worker gave: the writes it sent, then the status read after them (or why there isn't one), and
/// the mixer when Windows gave one.
#[derive(Debug)]
pub struct ReadResult {
    /// A person asked for this read (or for one that was merged into it), so the result is announced.
    pub user: bool,
    pub status: Result<DeviceStatus, String>,
    pub mixer: Option<MixerView>,
    /// Why `mixer` is `None`, where the system says (`g6_osaudio::read_mixer_checked`).
    pub mixer_why: Option<String>,
    /// Something the worker did on its own to say once: Linux's clock source fix that failed.
    pub notice: Option<String>,
    pub writes: Vec<WriteOutcome>,
    /// The effect stopped by itself (a frame failed: the G6 went away), and why. The window drops its effect.
    pub effect_ended: Option<String>,
    /// More parts of the same turn follow ([`Queue::split`]): this read-back is not the turn's last word.
    pub more: bool,
    /// Something to say about the mute an output switch was made under: its unmute failed, or was made after all.
    pub mute_notice: Option<String>,
    /// The read found the G6 switched to this output by something else than this window (its headphone jack, SBC).
    pub outside: Option<Output>,
    /// Whether an outside switch changed the shared memory (a switch by `g6` already wrote its target).
    pub outside_mdmix: bool,
    /// The full read's output, when the watch accepted it.
    pub accepted_output: Option<Output>,
    /// The output report this turn tried to send, including a send that returned an error.
    pub switch_attempted: Option<Output>,
    pub presence: Option<PresenceReading>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Listed,
    Absent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    Ready,
    NoInterface,
    Absent,
}

#[derive(Clone, Copy, Debug)]
pub struct PresenceSample {
    pub state: Presence,
    pub at: Instant,
}

#[derive(Clone, Copy, Debug)]
pub enum PresenceReading {
    WithStatus(PresenceSample),
    /// Enumeration alone, with no change to the window's status or mixer.
    Check(PresenceSample),
}

impl PresenceReading {
    fn sample(self) -> PresenceSample {
        match self {
            Self::WithStatus(sample) | Self::Check(sample) => sample,
        }
    }
}

impl ReadResult {
    /// Whether this result may take a running effect away when it finds the G6 away: not while more of the turn
    /// follows, and not when the turn's HID writes all went out (a G6 that took them is there; only its read-back
    /// failed).
    pub fn may_end_effect(&self) -> bool {
        let hid: Vec<_> = self
            .writes
            .iter()
            .filter(|w| !w.setting.is_mixer())
            .collect();
        let all_sent = !hid.is_empty() && hid.iter().all(|w| w.result.is_ok());
        !self.more && !all_sent
    }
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
                // An output switch is a barrier: a write queued before it went to the output it leaves, one after it
                // to the output it enters, so nothing is merged across it (the per-output memory keeps what was set
                // on each). Only writes after the last switch merge; a switch replaces another only when it is last.
                let from = self
                    .writes
                    .iter()
                    .rposition(|x| x.setting == Setting::Output)
                    .map_or(0, |i| i + 1);
                if w.setting == Setting::Output {
                    if from == self.writes.len() && from > 0 {
                        self.writes.pop();
                    }
                } else if let Some(i) = self.writes[from..]
                    .iter()
                    .position(|x| x.setting == w.setting)
                {
                    self.writes.remove(from + i);
                }
                self.writes.push(w);
            }
            Cmd::Effect(run) => self.effect = Some(EffectChange::Start(run)),
            Cmd::StopEffect { restore } => self.effect = Some(EffectChange::Stop { restore }),
        }
    }
}

impl Queue {
    /// The turn split around each output switch: a switch goes in a part of its own, so the writes before it are
    /// read back on the output they were made on, and the switch gets its read-back (and the G6 a moment to settle)
    /// before the writes meant for the output it enters. The read asked for goes with the last part.
    pub fn split(self) -> Vec<Queue> {
        let mut parts = Vec::new();
        let mut cur = Vec::new();
        for w in self.writes {
            let switch = w.setting == Setting::Output;
            if switch && !cur.is_empty() {
                parts.push(Queue {
                    writes: std::mem::take(&mut cur),
                    ..Queue::default()
                });
            }
            cur.push(w);
            if switch {
                parts.push(Queue {
                    writes: std::mem::take(&mut cur),
                    ..Queue::default()
                });
            }
        }
        if !cur.is_empty() || self.read || parts.is_empty() {
            parts.push(Queue {
                writes: cur,
                ..Queue::default()
            });
        }
        if let Some(last) = parts.last_mut() {
            last.read = self.read;
            last.user = self.user;
            last.effect = self.effect;
        }
        parts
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
    /// Why the last [`Device::mixer`] gave none, where the system said.
    fn mixer_why(&mut self) -> Option<String> {
        None
    }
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
    /// After a write that changed Direct mode: makes the G6's ALSA clock source follow it (Linux,
    /// `g6_osaudio::clock::follow`; nothing elsewhere and in the tests' fakes).
    fn follow_clock(&mut self, direct: bool) -> Result<(), g6_osaudio::clock::ClockError> {
        let _ = direct;
        Ok(())
    }
    /// Before the clock source follows: how many G6s HID lists; `None` where not told (`g6_osaudio::clock::guard`).
    fn hid_g6_count(&mut self) -> Option<usize> {
        None
    }
    /// The Direct mode the G6 reads now, from one query; `None` where not told.
    fn direct_mode_now(&mut self) -> Option<bool> {
        None
    }
    /// Linux: the clock source's item now, for a message (`g6_osaudio::clock::read`); `None` where not told.
    fn clock_item(&mut self) -> Option<String> {
        None
    }
    /// After a read: Linux's clock source set to match the Direct mode read, when they disagree, once per
    /// mismatch (`g6_osaudio::clock::Healer`). Nothing elsewhere and in the tests' fakes.
    /// Returns what to tell the person: a fix that failed, once per mismatch (`None` otherwise).
    fn heal_clock(&mut self, direct: Option<bool>) -> Option<String> {
        let _ = direct;
        None
    }
    /// Whether the last read put off probing a format list: the worker reads again once that read was delivered.
    fn formats_put_off(&mut self) -> bool {
        false
    }
    /// Whether the G6's HID interface is listed now, by enumeration alone (nothing is opened or written); `None`
    /// when that can't be told. The idle worker asks it every [`PRESENCE_EVERY`] to notice an unplug or replug.
    fn present(&mut self) -> Option<bool> {
        None
    }
    fn listing(&mut self) -> Option<Listing> {
        self.present().map(|listed| {
            if listed {
                Listing::Ready
            } else {
                Listing::Absent
            }
        })
    }
    fn notifications_enabled(&self) -> bool {
        false
    }
    /// The listing from the last status read, independently of whether the queries answered.
    fn read_presence(&self) -> Option<PresenceSample> {
        None
    }
    /// The output the G6 is on now, from one query; `None` when it didn't answer (or where not told). Quick while an
    /// effect's frames go out: it then waits at most [`HELD_WAIT`], on the handle the frames use.
    fn output_now(&mut self) -> Option<Output> {
        None
    }
    fn output_after_read(&mut self) -> Option<Output> {
        self.output_now()
    }
    fn output_clock(&self) -> Instant {
        Instant::now()
    }
    fn output_pause(&mut self, delay: Duration) {
        pause(self, delay);
    }
    /// The G6 was seen on `now`, switched by something else than this window: the per-output memory takes note
    /// (`g6_device::note_output`). Writes nothing to the G6.
    fn found_on(&mut self, now: Output) -> bool {
        let _ = now;
        true
    }
    /// Whether the person wants playback muted while the window switches the output (`Prefs::mute_switch`), as it is
    /// set now.
    fn mutes_switches(&self) -> bool {
        false
    }
    /// The playback endpoint (`None`: the one the Mute button sets) and whether it is muted
    /// (`g6_osaudio::playback_mute`).
    fn playback_mute(&mut self, endpoint: Option<&str>) -> Result<(String, bool), String> {
        let _ = endpoint;
        Err("not available".into())
    }
    /// Mutes or unmutes that endpoint, on the worker's own account (`quiet`): no person's change.
    fn set_playback_mute(&mut self, endpoint: &str, muted: bool) -> Result<(), String> {
        let _ = (endpoint, muted);
        Err("not available".into())
    }
    /// Notes on disk that `endpoint` is about to be muted for a switch (`quiet::mark`). Without the note nothing is
    /// muted.
    fn mark_mute(&mut self, endpoint: &str) -> Result<(), String> {
        let _ = endpoint;
        Ok(())
    }
    /// Takes the note away. False when it is still there.
    fn unmark_mute(&mut self) -> bool {
        true
    }
    /// The endpoint an earlier run noted and never unmuted.
    fn marked_mute(&mut self) -> Option<String> {
        None
    }
    /// Whether the window is closing: the worker sends nothing more and reads no more than it must.
    fn leaving(&self) -> bool {
        false
    }
    /// After an output switch: whether it went out, so the memory from [`Device::output_memory`] is written (or
    /// dropped).
    fn switch_sent(&mut self, sent: bool) {
        let _ = sent;
    }
    /// After an output switch that went out but that the read-back didn't show (still the old output, or the window
    /// closed first): the memory is kept without a last target.
    fn switch_unsure(&mut self) {}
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
    Ok(reports_with(action, Before::default())?
        .into_iter()
        .flatten()
        .collect())
}

/// [`reports_of`], with what the G6 was read to hold before the write.
fn reports_with(action: &Action, before: Before) -> Result<Vec<Vec<HidReport>>, String> {
    let mut out = Vec::new();
    for b in action.batches(&mut NoHost(before)).map_err(|e| e.0)? {
        match b {
            Batch::Hid(r) => out.push(r),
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
/// write. Check the output again, in case it moved during the full read.
fn read_before(dev: &mut dyn Device, action: &Action) -> Before {
    match action {
        Action::SetOutput(to) => {
            let mut status = None;
            for _ in 0..3 {
                if dev.leaving() {
                    break;
                }
                let read = dev.read().ok();
                let Some(output) = read.as_ref().and_then(|s| s.output.as_deref()) else {
                    break;
                };
                if dev.leaving() || dev.output_after_read().is_none_or(|at| at.name() == output) {
                    status = read;
                    break;
                }
            }
            Before {
                // Closing cut it short: the switch isn't sent.
                restore: if dev.leaving() {
                    None
                } else {
                    dev.output_memory(&status.unwrap_or_default(), *to)
                },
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
#[cfg(test)]
pub fn serve(dev: &mut dyn Device, q: &Queue) -> ReadResult {
    serve_checked(dev, q, None, &mut Known::default(), &mut |_| None).0
}

/// Sleeps `d`, but no longer once the window starts closing.
pub fn pause(dev: &(impl Device + ?Sized), d: Duration) {
    const SLICE: Duration = Duration::from_millis(20);
    let until = Instant::now() + d;
    while !dev.leaving() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        thread::sleep(left.min(SLICE));
    }
}

/// How long after an answer that a write's output isn't in use the G6 is asked once more: right after another write it
/// can answer wrongly for a moment. Not measured on the hardware.
#[cfg(not(test))]
const ASK_AGAIN: Duration = Duration::from_millis(50);
#[cfg(test)]
const ASK_AGAIN: Duration = Duration::from_millis(1);

/// The output the G6 is on right before a write meant for `meant`, when it answers, and whether it is another one and
/// the G6 named it twice.
fn output_before(dev: &mut dyn Device, meant: Output, wrote: bool) -> Option<(Output, bool)> {
    let first = dev.output_now();
    if first == Some(meant) || dev.leaving() {
        return first.map(|at| (at, false));
    }
    let delay = if wrote && first.is_some() {
        crate::watch::WATCH_CONFIRM
    } else {
        ASK_AGAIN
    };
    dev.output_pause(delay);
    if dev.leaving() {
        return None;
    }
    let again = dev.output_now();
    again
        .or(first)
        .map(|at| (at, again.is_some() && first == again))
}

const OUTPUT_CHECK_AGE: Duration = Duration::from_millis(100);

fn confirm_switch(dev: &mut dyn Device, to: Output) -> bool {
    use crate::quiet::{CONFIRM_GAP, CONFIRM_WAIT, UNMUTE_SETTLE};
    let until = dev.output_clock() + CONFIRM_WAIT;
    while !dev.leaving() {
        if dev.output_now() == Some(to) {
            dev.output_pause(UNMUTE_SETTLE);
            return true;
        }
        let left = until.saturating_duration_since(dev.output_clock());
        if left.is_zero() {
            break;
        }
        dev.output_pause(left.min(CONFIRM_GAP));
    }
    false
}

fn restore_output(dev: &mut dyn Device, w: &Write, restore: &[HidReport]) -> Option<String> {
    dev.send(w, restore).err().map(|e| {
        format!("The output switched, but its saved EQ and SBX could not be restored: {e}")
    })
}

/// The endpoint the window's Mute button sets now.
fn muted_at(dev: &mut dyn Device) -> Option<String> {
    dev.playback_mute(None).ok().map(|(name, _)| name)
}

/// The playback mute the last of `writes` that sets it asks for.
fn mute_in<'a>(writes: impl DoubleEndedIterator<Item = &'a Write>) -> Option<bool> {
    writes.rev().find_map(|w| match (w.setting, w.val) {
        (Setting::MasterMute, Val::On(m)) => Some(m),
        _ => None,
    })
}

/// [`serve`], with every write refused unsent when `blocked` says why (an output switch before it failed). Writes
/// not yet sent when the window starts closing are refused too, and so is one meant for the output the G6 was last
/// read (`known.seen`) not to be on. Also gives back why the later parts of the turn are not to be sent: an output
/// switch that failed, or that went out but after which the G6 still reports another output. `asked` gives the playback
/// mute the person has asked for since, or for later in the turn (given true, since only: the later parts are not to be
/// sent). It wins over the unmute after a switch.
fn serve_checked(
    dev: &mut dyn Device,
    q: &Queue,
    blocked: Option<&str>,
    known: &mut Known,
    asked: &mut dyn FnMut(bool) -> Option<bool>,
) -> (ReadResult, Option<String>) {
    let mut wrote = false;
    // None before the first check; Some(None) after two unanswered queries.
    let mut checked: Option<Option<Instant>> = None;
    known.confirmed = None;
    // The output a switch that went out was to enter, and whether its send failed.
    let mut switched: Option<Output> = None;
    let mut switch_failed = false;
    let mut switch_attempted = None;
    let mut saved_output = None;
    // This turn sent a Direct mode change (and the clock followed it).
    let mut followed = false;
    let mut writes = q
        .writes
        .iter()
        .enumerate()
        .map(|(index, w)| {
            let mut follow_up = None;
            let mut recheck = false;
            // It may have switched by itself since the last read: a value kept per output must not reach the other one.
            if let Some(on) = w.on
                && known.confirmed.is_none_or(|at| at == on)
                && checked.is_none_or(|answer| {
                    answer.is_some_and(|at| {
                        dev.output_clock().saturating_duration_since(at) >= OUTPUT_CHECK_AGE
                    })
                })
                && blocked.is_none()
                && !dev.leaving()
            {
                let answer = output_before(dev, on, wrote);
                checked = Some(answer.map(|_| dev.output_clock()));
                if let Some((at, sure)) = answer {
                    known.seen = Some(at);
                    known.confirmed = sure.then_some(at);
                }
            }
            let seen = known.seen;
            // Where the person's own mute goes, when ours is in place.
            let ours = w.setting == Setting::MasterMute && known.quiet.holds();
            let mute_at = if ours { muted_at(dev) } else { None };
            let result = match &w.target {
                _ if blocked.is_some() => Err(blocked.unwrap_or_default().to_string()),
                _ if dev.leaving() => Err(NOT_SENT_LEAVING.into()),
                // Meant for the output the G6 was last read not to be on (a switch that didn't take, say).
                _ if w.on.zip(seen).is_some_and(|(on, at)| on != at) => Err(format!(
                    "{NOT_SENT_REPORTS}{}",
                    seen.map_or("", Output::name)
                )),
                Target::Hid(action) => {
                    let before = read_before(dev, action);
                    // Closed during that read, which was cut short: a switch would go out without the settings kept
                    // for its output. It doesn't go, and the memory stays as it was.
                    if dev.leaving() {
                        if matches!(action, Action::SetOutput(_)) {
                            dev.switch_sent(false);
                        }
                        return WriteOutcome {
                            setting: w.setting,
                            val: w.val,
                            result: Err(NOT_SENT_LEAVING.into()),
                            follow_up,
                            recheck,
                        };
                    }
                    wrote = true;
                    let result = reports_with(action, before).and_then(|batches| {
                        let mut batches = batches.into_iter();
                        let r;
                        if let Action::SetOutput(to) = action {
                            r = batches.next().unwrap_or_default();
                            known.quiet.begin(dev);
                            if dev.leaving() {
                                return Err(NOT_SENT_LEAVING.into());
                            }
                            switch_attempted = Some(*to);
                        } else {
                            r = batches.by_ref().flatten().collect();
                        }
                        let sent = dev.send(w, &r);
                        known.sent(known.clock());
                        sent?;
                        if let Some(restore) = batches.next() {
                            saved_output = Some((index, w, restore));
                        }
                        // Linux: the ALSA clock source follows the Direct mode just sent. One that doesn't is said
                        // apart: the Direct mode write itself went out.
                        if let Some(direct) = action.direct_mode_after(&[Batch::Hid(r)]) {
                            followed = true;
                            let g6s = dev.hid_g6_count();
                            // a G6 still settling can answer the old Direct mode, or nothing, for a moment: asked
                            // again until it reads what was sent
                            let mut now = dev.direct_mode_now();
                            for _ in 1..g6_osaudio::clock::POLL_TRIES {
                                if now == Some(direct) {
                                    break;
                                }
                                thread::sleep(CLOCK_POLL_GAP);
                                now = dev.direct_mode_now();
                            }
                            let current = dev.clock_item();
                            let err =
                                g6_osaudio::clock::guard(direct, g6s, now, current.as_deref())
                                    .and_then(|()| dev.follow_clock(direct))
                                    .err();
                            recheck = err.as_ref().is_some_and(|e| e.unconfirmed.is_some());
                            follow_up = err.map(|e| g6_osaudio::clock::failure(direct, &e));
                        }
                        Ok(())
                    });
                    if let Action::SetOutput(to) = action {
                        if result.is_ok() {
                            switched = Some(*to);
                        } else if switch_attempted.is_some() {
                            // A send that failed may still have got its switch report out: the memory is kept, with
                            // no last target. One that went out is committed once the read-back agrees.
                            switched = None;
                            switch_failed = true;
                            dev.switch_unsure();
                            known.switch_unsure();
                        } else {
                            dev.switch_sent(false);
                        }
                    }
                    result
                }
                Target::Os(os) => dev.os_write(w, os),
            };
            if let (Setting::MasterMute, Val::On(muted)) = (w.setting, w.val) {
                match &result {
                    Ok(()) if ours => {
                        let at = mute_at.or_else(|| muted_at(dev));
                        known.quiet.person(dev, at.as_deref());
                    }
                    Ok(()) => {}
                    // One not written only because the window closes is still what they asked for last.
                    Err(e) => known
                        .quiet
                        .last_asked(Some(muted && e.as_str() == NOT_SENT_LEAVING)),
                }
            }
            WriteOutcome {
                setting: w.setting,
                val: w.val,
                result,
                follow_up,
                recheck,
            }
        })
        .collect::<Vec<_>>();
    // Before the read-back, which can take long when the G6 is silent: playback is muted for no longer than it has to
    // be, and the mixer read below never shows the mute as the person's.
    let confirmed = switched.is_some_and(|to| {
        (known.quiet.holds() || saved_output.is_some()) && confirm_switch(dev, to)
    });
    let mut restore_failed = false;
    if confirmed
        && saved_output.is_some()
        && !dev.leaving()
        && dev.output_now() == switched
        && !dev.leaving()
        && let Some((i, w, restore)) = saved_output.take()
    {
        writes[i].follow_up = restore_output(dev, w, &restore);
        restore_failed = writes[i].follow_up.is_some();
    }
    let mute_notice = known
        .quiet
        .release(dev, asked(switch_failed || blocked.is_some()));
    if confirmed
        && dev.leaving()
        && saved_output.is_some()
        && dev.output_now() == switched
        && let Some((i, w, restore)) = saved_output.take()
    {
        writes[i].follow_up = restore_output(dev, w, &restore);
        restore_failed = writes[i].follow_up.is_some();
    }
    let mut status = dev.read();
    // A turn that sent a Direct mode change has had the clock follow it already: a read right after could still
    // show the old Direct mode, and healing from it would turn the clock back.
    let notice = if followed { None } else { heal(dev, &status) };
    // Right after a write, an output switch above all, the G6 can leave a query unanswered while it settles. A
    // read-back without the output is read again, a little later, a few times.
    if !writes.is_empty() {
        for _ in 0..SETTLE_TRIES {
            // A read where the G6 answered nothing is read again too: right after a switch it can say nothing at
            // all. One that found no G6, or that the window's closing cut short, is not.
            let again = match &status {
                Ok(s) => s.output.is_none(),
                Err(e) => e == NO_ANSWER,
            };
            if !again || dev.leaving() {
                break;
            }
            pause(dev, SETTLE_GAP);
            status = dev.read();
        }
    }
    let mut stop = switch_failed.then(|| NOT_SENT_SWITCH.to_string());
    if let Some(to) = switched {
        // A switch that went out but that the read-back doesn't show yet is read again a few times; one the G6
        // still contradicts after that is taken as not made: its memory is not committed and the later parts,
        // meant for the output it was to enter, are not sent.
        let other = |st: &Result<DeviceStatus, String>| match st {
            Ok(s) => s.output.clone().filter(|o| o != to.name()),
            Err(_) => None,
        };
        let mut cut = false;
        for _ in 0..SETTLE_TRIES {
            if other(&status).is_none() {
                break;
            }
            if dev.leaving() {
                cut = true;
                break;
            }
            pause(dev, SETTLE_GAP);
            let again = dev.read();
            // A read that failed keeps the last answer: it says nothing about the output.
            if again.as_ref().is_ok_and(|s| s.output.is_some()) || status.is_err() {
                status = again;
            }
        }
        let shown = status.as_ref().ok().and_then(|s| s.output.as_deref());
        match other(&status) {
            // Made only when the G6 is seen on the output it was sent to.
            None if shown == Some(to.name()) || (confirmed && saved_output.is_none()) => {
                if saved_output.is_some() {
                    dev.output_pause(crate::quiet::UNMUTE_SETTLE);
                    for attempt in 0..3 {
                        if attempt != 0 {
                            dev.output_pause(ASK_AGAIN);
                        }
                        let Some(at) = dev.output_now() else { continue };
                        if at != to {
                            stop = Some(format!("{NOT_SENT_STILL}{}", at.name()));
                        } else if let Some((i, w, restore)) = saved_output.take() {
                            writes[i].follow_up = restore_output(dev, w, &restore);
                            restore_failed = writes[i].follow_up.is_some();
                            status = dev.read();
                            if let Some(o) = other(&status) {
                                stop = Some(format!("{NOT_SENT_STILL}{o}"));
                            }
                        }
                        break;
                    }
                }
                if saved_output.is_none() && stop.is_none() {
                    known.switched(to);
                }
                if saved_output.is_some() || restore_failed || stop.is_some() {
                    dev.switch_unsure();
                    known.switch_unsure();
                } else {
                    dev.switch_sent(true);
                }
            }
            // The window closing cut the re-reads short, or no read gave the output: unknown.
            None => {
                dev.switch_unsure();
                known.switch_unsure();
            }
            Some(_) if cut => {
                dev.switch_unsure();
                known.switch_unsure();
            }
            Some(o) => {
                dev.switch_unsure();
                known.switch_unsure();
                stop = Some(format!("{NOT_SENT_STILL}{o}"));
            }
        }
        if let Some((i, _, _)) = saved_output
            && other(&status).is_none()
        {
            writes[i].follow_up =
                Some("The output switched, but its saved EQ and SBX were not restored.".into());
        }
    }
    known.there = Some(status.is_ok());
    let mut outside = None;
    let read_output = status
        .as_ref()
        .ok()
        .and_then(|s| s.output.as_deref())
        .and_then(Output::from_name);
    if let Some(o) = read_output {
        known.seen = Some(o);
        // A turn that switched the output has its own say on where the G6 is, above.
        if switched.is_none() && !switch_failed {
            outside = known.note(dev, o, wrote);
        }
    }
    let presence = dev
        .read_presence()
        .or_else(|| {
            status.is_ok().then(|| PresenceSample {
                state: Presence::Listed,
                at: Instant::now(),
            })
        })
        .map(PresenceReading::WithStatus);
    let mut mixer = if dev.leaving() { None } else { dev.mixer() };
    if let (Some(v), Some(held)) = (mixer.as_mut(), known.quiet.disguised())
        && v.master_name.as_deref().is_none_or(|n| n == held)
    {
        v.master.muted = Some(false);
        v.mix_muted = Some(false);
    }
    let r = ReadResult {
        user: q.user,
        presence,
        status,
        mixer,
        mixer_why: if dev.leaving() { None } else { dev.mixer_why() },
        notice,
        writes,
        effect_ended: None,
        more: false,
        mute_notice,
        outside: outside.map(|(output, _)| output),
        outside_mdmix: outside.is_some_and(|(_, external)| external),
        accepted_output: read_output.filter(|&o| known.settled_output() == Some(o)),
        switch_attempted,
    };
    (r, stop)
}

/// How far apart the G6 is asked for its Direct mode before the clock follows (`g6_osaudio::clock::POLL_GAP`).
#[cfg(not(test))]
const CLOCK_POLL_GAP: Duration = g6_osaudio::clock::POLL_GAP;
#[cfg(test)]
const CLOCK_POLL_GAP: Duration = Duration::from_millis(1);

/// How often, and how far apart, a read-back that came without the output is read again.
const SETTLE_TRIES: usize = 3;
#[cfg(not(test))]
const SETTLE_GAP: Duration = Duration::from_millis(400);
#[cfg(test)]
const SETTLE_GAP: Duration = Duration::from_millis(1);

/// After a read of the G6: Linux's clock source follows the Direct mode read when they disagree (once).
fn heal(dev: &mut dyn Device, status: &Result<DeviceStatus, String>) -> Option<String> {
    match status {
        Ok(s) => dev.heal_clock(s.direct_mode),
        Err(_) => None,
    }
}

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
    /// Time to see whether the G6 is still (or again) there, or whether its output was switched.
    Check,
}

/// How often the idle worker looks for the G6 being plugged in or out.
#[cfg(not(test))]
pub const PRESENCE_EVERY: Duration = Duration::from_secs(3);
#[cfg(test)]
pub const PRESENCE_EVERY: Duration = Duration::from_millis(300);

const PRESENCE_RECHECK: Duration = Duration::from_millis(PRESENCE_EVERY.as_millis() as u64 / 6);
pub(crate) const PRESENCE_GAP: Duration =
    Duration::from_millis(PRESENCE_RECHECK.as_millis() as u64 * 2);
pub(crate) const PRESENCE_SETTLE: Duration =
    Duration::from_millis(PRESENCE_RECHECK.as_millis() as u64 * 4);

struct PresenceWatch {
    last: Option<Presence>,
    next: Instant,
    fast_until: Instant,
    last_sample: Option<Instant>,
    confirm_until: Option<Instant>,
    enabled: bool,
    missing_interface: bool,
    unanswered: bool,
    failed_listings_since: Option<Instant>,
}

const FAST_LISTING_FAILURE_LIMIT: Duration = Duration::from_secs(10);

impl PresenceWatch {
    fn new(now: Instant) -> Self {
        Self {
            last: None,
            next: now + PRESENCE_EVERY,
            fast_until: now,
            last_sample: None,
            confirm_until: None,
            enabled: false,
            missing_interface: false,
            unanswered: false,
            failed_listings_since: None,
        }
    }

    fn deliver(
        &mut self,
        r: ReadResult,
        effect_running: bool,
        deliver: &mut dyn FnMut(ReadResult),
    ) {
        self.deliver_at(Instant::now(), r, effect_running, deliver);
    }

    fn deliver_at(
        &mut self,
        at: Instant,
        r: ReadResult,
        effect_running: bool,
        deliver: &mut dyn FnMut(ReadResult),
    ) {
        if let Some(sample) = r.presence.map(PresenceReading::sample) {
            let changed = self
                .last
                .replace(sample.state)
                .is_some_and(|last| last != sample.state);
            let gap = self
                .last_sample
                .replace(sample.at)
                .is_some_and(|last| sample.at.saturating_duration_since(last) > PRESENCE_GAP);
            if changed {
                self.confirm_until = Some(sample.at + PRESENCE_SETTLE);
            } else if self.confirm_until.is_some_and(|due| sample.at >= due) {
                self.confirm_until = None;
            }
            if changed || (gap && self.next <= self.fast_until) {
                self.recheck(sample.at);
            }
        }
        if !matches!(r.presence, Some(PresenceReading::Check(_))) {
            let error = r.status.as_ref().err().map(String::as_str);
            self.missing_interface = error == Some(STATUS_NOT_FOUND);
            let silent = error == Some(NO_ANSWER)
                && matches!(
                    r.presence,
                    Some(PresenceReading::WithStatus(PresenceSample {
                        state: Presence::Listed,
                        ..
                    }))
                );
            let newly_silent = silent && !self.unanswered;
            self.unanswered = silent;
            if newly_silent
                || r.effect_ended.is_some()
                || (effect_running && r.status.is_err() && r.may_end_effect())
            {
                self.recheck(at);
            }
        }
        deliver(r);
    }

    /// Enumerate once, returning whether the worker should read status again.
    fn poll(
        &mut self,
        dev: &mut dyn Device,
        known: &mut Known,
        effect_running: bool,
        now: impl FnOnce() -> Instant,
        deliver: &mut dyn FnMut(ReadResult),
    ) -> bool {
        let fast = self.next <= self.fast_until;
        let listing = dev.listing();
        let at = now();
        let recovering = listing.is_some() && self.failed_listings_since.is_some();
        self.after_check(at, fast, listing.is_some());
        if let Some(listing) = listing {
            let state = if listing != Listing::Absent {
                Presence::Listed
            } else {
                Presence::Absent
            };
            let sample = PresenceSample { state, at };
            let changed = self.last.is_some_and(|last| last != state);
            let unplugged = listing == Listing::Absent && (changed || known.there == Some(true));
            let lost_interface = listing == Listing::NoInterface && !self.missing_interface;
            let recovered_interface = listing == Listing::Ready && self.missing_interface;
            let status_error = if unplugged {
                Some(NO_DEVICE)
            } else if lost_interface {
                Some(STATUS_NOT_FOUND)
            } else {
                None
            };
            if status_error.is_some() {
                known.there = Some(false);
            }
            let reading = if status_error.is_some() {
                PresenceReading::WithStatus(sample)
            } else {
                PresenceReading::Check(sample)
            };
            if fast
                || recovering
                || changed
                || self.confirm_until.is_some()
                || self.last.is_none()
                || status_error.is_some()
            {
                let mixer = status_error.is_some() && !dev.leaving();
                self.deliver_at(
                    at,
                    ReadResult {
                        user: false,
                        status: Err(status_error.unwrap_or_default().into()),
                        mixer: if mixer { dev.mixer() } else { None },
                        mixer_why: if mixer { dev.mixer_why() } else { None },
                        notice: None,
                        writes: Vec::new(),
                        effect_ended: None,
                        more: false,
                        mute_notice: None,
                        outside: None,
                        outside_mdmix: false,
                        accepted_output: None,
                        switch_attempted: None,
                        presence: Some(reading),
                    },
                    effect_running,
                    deliver,
                );
            }
            // Retry a failed status read on a replug or after the fast listings finish.
            if listing == Listing::Ready
                && !dev.leaving()
                && known.there == Some(false)
                && (!fast || changed || recovered_interface || at >= self.fast_until)
            {
                return true;
            }
        }
        false
    }

    fn due(&self, effect_running: bool) -> Option<Instant> {
        (!effect_running || self.next <= self.fast_until || self.failed_listings_since.is_some())
            .then_some(self.next)
    }

    fn recheck(&mut self, now: Instant) {
        if !self.enabled
            || self.failed_listings_since.is_some_and(|since| {
                now.saturating_duration_since(since) >= FAST_LISTING_FAILURE_LIMIT
            })
        {
            return;
        }
        self.fast_until = self.fast_until.max(now + PRESENCE_SETTLE);
        self.next = self.next.min(now + PRESENCE_RECHECK);
    }

    fn after_check(&mut self, at: Instant, fast: bool, answered: bool) {
        if answered {
            if self.failed_listings_since.take().is_some() {
                self.recheck(at);
            }
        } else if fast {
            let since = *self.failed_listings_since.get_or_insert(at);
            if at >= since + FAST_LISTING_FAILURE_LIMIT {
                self.fast_until = at;
                self.next = at + PRESENCE_EVERY;
                return;
            }
        }
        if fast && !answered && at >= self.fast_until {
            self.fast_until = at + PRESENCE_RECHECK;
        }
        if fast
            && self
                .last_sample
                .is_some_and(|last| at.saturating_duration_since(last) > PRESENCE_GAP)
        {
            self.recheck(at);
            if self.confirm_until.is_some() {
                self.confirm_until = Some(at + PRESENCE_SETTLE);
            }
        }
        self.next = if at < self.fast_until {
            let next = (at + PRESENCE_RECHECK).min(self.fast_until);
            self.failed_listings_since
                .map_or(next, |since| next.min(since + FAST_LISTING_FAILURE_LIMIT))
        } else {
            at + PRESENCE_EVERY
        };
    }
}

/// How long the output query may take while an effect runs. It goes out right after a frame, when at least this long
/// is left until the next, so it doesn't make one late (a query on an open handle is answered within a millisecond).
const HELD_WAIT: Duration = Duration::from_millis(15);

/// The commands sent to the worker, with those looked at ahead of their turn.
struct Inbox<'a> {
    rx: &'a Receiver<Cmd>,
    ahead: VecDeque<Cmd>,
}

impl<'a> Inbox<'a> {
    fn new(rx: &'a Receiver<Cmd>) -> Inbox<'a> {
        Inbox {
            rx,
            ahead: VecDeque::new(),
        }
    }

    fn try_recv(&mut self) -> Result<Cmd, mpsc::TryRecvError> {
        self.ahead
            .pop_front()
            .map_or_else(|| self.rx.try_recv(), Ok)
    }

    fn recv_timeout(&mut self, d: Duration) -> Result<Cmd, RecvTimeoutError> {
        self.ahead
            .pop_front()
            .map_or_else(|| self.rx.recv_timeout(d), Ok)
    }

    /// The playback mute the commands waiting ask for, if any. They stay waiting.
    fn mute_asked(&mut self) -> Option<bool> {
        self.ahead.extend(self.rx.try_iter());
        mute_in(self.ahead.iter().filter_map(|c| match c {
            Cmd::Write(w) => Some(w),
            _ => None,
        }))
    }
}

/// Whether a check due at `check` goes before the frame due at `frame`: it fits in before it, or it has been put off for
/// so long, behind frames that run late, that it goes first.
fn check_first(check: Option<Instant>, frame: Instant, now: Instant) -> bool {
    check.is_some_and(|at| at + WATCH_EVERY <= now || (at <= now && now + HELD_WAIT <= frame))
}

/// Waits for the next command, the running effect's next frame or the next check (`check`; `None`: none is due while
/// this effect runs), whichever comes first.
fn next_wake(rx: &mut Inbox, running: Option<&Effector>, check: Option<Instant>) -> Wake {
    // A command waiting is taken before a frame or a check that is due: frames that keep running late (a slow write)
    // must not starve a stop, a write or the window closing.
    match rx.try_recv() {
        Ok(c) => return Wake::Cmd(c),
        Err(mpsc::TryRecvError::Disconnected) => return Wake::HungUp,
        Err(mpsc::TryRecvError::Empty) => {}
    }
    let now = Instant::now();
    let Some(e) = running else {
        let wait = check.map_or(PRESENCE_EVERY, |at| at.saturating_duration_since(now));
        return match rx.recv_timeout(wait) {
            Ok(c) => Wake::Cmd(c),
            Err(RecvTimeoutError::Timeout) => Wake::Check,
            Err(RecvTimeoutError::Disconnected) => Wake::HungUp,
        };
    };
    let due = e.next_due();
    if check_first(check, due, now) {
        return Wake::Check;
    }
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
        on: None,
    };
    let _ = dev.send(&w, &reports);
}

/// A status read of the worker's own, quiet.
fn read_quietly(dev: &mut dyn Device, known: &mut Known) -> ReadResult {
    let q = Queue {
        read: true,
        ..Queue::default()
    };
    serve_checked(dev, &q, None, known, &mut |_| None).0
}

/// A frame that failed (the G6 went away): the effect stops without putting a colour back, and the window is told why,
/// with a fresh read so it also sees where the device now stands.
fn stop_without_restore(
    dev: &mut dyn Device,
    running: &mut Option<Effector>,
    deliver: &mut dyn FnMut(ReadResult),
    known: &mut Known,
    why: String,
) {
    *running = None;
    dev.end_frames();
    let mut r = read_quietly(dev, known);
    r.effect_ended = Some(format!("The lighting effect stopped: {why}"));
    deliver(r);
}

/// The worker thread: commands are merged into a turn and served, and between turns a running effect's frames go out,
/// one per interval, with no status read of their own.
pub(crate) fn run(
    dev: &mut dyn Device,
    rx: &Receiver<Cmd>,
    peak: &Peak,
    deliver: &mut dyn FnMut(ReadResult),
) {
    let mut known = Known::default();
    known.quiet = Quiet::load(dev);
    let ended = catch_unwind(AssertUnwindSafe(|| {
        run_loop(dev, &mut Inbox::new(rx), peak, deliver, &mut known);
    }));
    // However the loop ended, playback is not left muted. After a panic not even for a mute that was asked for: nothing
    // is left to write it, or to undo it from.
    if ended.is_err() {
        known.quiet.last_asked(Some(false));
    }
    known.quiet.end(dev);
    if let Err(panic) = ended {
        resume_unwind(panic);
    }
}

fn run_loop(
    dev: &mut dyn Device,
    rx: &mut Inbox,
    peak: &Peak,
    deliver: &mut dyn FnMut(ReadResult),
    known: &mut Known,
) {
    let mut running: Option<Effector> = None;
    let mut watch = Watch::new(Instant::now());
    let mut presence = PresenceWatch::new(Instant::now());
    loop {
        if presence.enabled && !dev.notifications_enabled() {
            presence.failed_listings_since = None;
            if presence.next <= presence.fast_until {
                presence.next = Instant::now() + PRESENCE_EVERY;
            }
        }
        presence.enabled = dev.notifications_enabled();
        let check = [
            (known.there == Some(true)).then_some(watch.next),
            presence.due(running.is_some()),
            known.quiet.due(),
        ]
        .into_iter()
        .flatten()
        .min();
        match next_wake(rx, running.as_ref(), check) {
            Wake::Check => {
                if dev.leaving() {
                    continue;
                }
                // An unmute that failed is tried again, the G6 being back perhaps; made, the window is told.
                if known.quiet.due().is_some_and(|at| at <= Instant::now()) {
                    known.quiet.tidy(dev);
                    if let Some(said) = known.quiet.release(dev, None) {
                        let mut r = read_quietly(dev, known);
                        r.mute_notice = Some(said);
                        presence.deliver(r, running.is_some(), deliver);
                    }
                }
                if presence
                    .due(running.is_some())
                    .is_some_and(|at| at <= Instant::now())
                    && presence.poll(dev, known, running.is_some(), Instant::now, deliver)
                {
                    presence.deliver(read_quietly(dev, known), running.is_some(), deliver);
                    watch.rest(Instant::now());
                    continue;
                }
                if !dev.leaving()
                    && known.there == Some(true)
                    && watch.next <= Instant::now()
                    && watch.changed(dev, known)
                {
                    presence.deliver(read_quietly(dev, known), running.is_some(), deliver);
                }
            }
            Wake::HungUp => {
                // The window closed. The unmute owed goes first: the window waits for a bounded time only.
                known.quiet.end(dev);
                // A running effect puts its colour back before the thread leaves.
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
                        stop_without_restore(
                            dev,
                            &mut running,
                            &mut |r| presence.deliver(r, false, deliver),
                            known,
                            why,
                        );
                        continue;
                    }
                };
                if let Err(err) = dev.frame(&reports) {
                    stop_without_restore(
                        dev,
                        &mut running,
                        &mut |r| presence.deliver(r, false, deliver),
                        known,
                        err,
                    );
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
                serve_turn(dev, q, known, &mut || rx.mute_asked(), &mut |r| {
                    presence.deliver(r, running.is_some(), deliver)
                });
                // The first read lists the formats in use alone; their probe follows, in a read of its own.
                if dev.formats_put_off() {
                    presence.deliver(read_quietly(dev, known), running.is_some(), deliver);
                }
                if presence.next > presence.fast_until {
                    presence.next = Instant::now() + PRESENCE_EVERY;
                }
                watch.rest(Instant::now());
            }
        }
    }
}

/// [`serve_turn`] on its own.
#[cfg(test)]
pub fn serve_parts(dev: &mut dyn Device, q: Queue, deliver: &mut dyn FnMut(ReadResult)) {
    serve_parts_seen(dev, q, &mut Known::default(), deliver);
}

/// [`serve_turn`] with nothing waiting behind it.
#[cfg(test)]
pub fn serve_parts_seen(
    dev: &mut dyn Device,
    q: Queue,
    known: &mut Known,
    deliver: &mut dyn FnMut(ReadResult),
) {
    serve_turn(dev, q, known, &mut || None, deliver);
}

/// Serves a turn part by part ([`Queue::split`]). Once an output switch fails, the later parts' writes, meant for the
/// output it was to enter, are refused unsent; once the window starts closing, no further part is served. `known` is
/// carried from turn to turn: a write meant for the output the last read didn't show is refused unsent. `asked` gives
/// the playback mute asked for by the commands waiting behind this turn.
fn serve_turn(
    dev: &mut dyn Device,
    q: Queue,
    known: &mut Known,
    asked: &mut dyn FnMut() -> Option<bool>,
    deliver: &mut dyn FnMut(ReadResult),
) {
    let mut blocked: Option<String> = None;
    let parts = q.split();
    let last = parts.len().saturating_sub(1);
    // The mute asked for in each part and those after it.
    let from: Vec<Option<bool>> = (0..=parts.len())
        .map(|i| mute_in(parts[i..].iter().flat_map(|p| &p.writes)))
        .collect();
    for (i, part) in parts.into_iter().enumerate() {
        if dev.leaving() {
            // The mute asked for last still decides whether ours is undone, though it isn't written; not one that would
            // have been refused.
            let unserved = if blocked.is_some() {
                Some(false)
            } else {
                from[i]
            };
            known.quiet.last_asked(asked().or(unserved));
            return;
        }
        let (mut r, stop) = serve_checked(dev, &part, blocked.as_deref(), known, &mut |refused| {
            asked().or(from[i + 1].filter(|_| !refused))
        });
        r.more = i < last;
        if blocked.is_none() {
            blocked = stop;
        }
        deliver(r);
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
    /// Playback is muted while the output is switched ([`Worker::mute_switches`]).
    mute_switches: Arc<AtomicBool>,
    notifications: Arc<AtomicBool>,
    /// Playback is muted for a switch and not unmuted yet (`Device::mark_mute`).
    owed: Arc<AtomicBool>,
    /// What [`Worker::stop`] found: the thread had ended. True too where there never was one.
    ended: bool,
}

/// How long [`Worker::stop`] waits for the thread to put a colour back and leave.
const STOP_WAIT: Duration = Duration::from_secs(1);
/// How long it waits in all while playback is still muted for a switch: macOS can take 2 s for a mute, and Linux's
/// `amixer` as long before it is given up. Past it the note on disk has the next start unmute.
pub const STOP_MUTED: Duration = Duration::from_secs(5);

/// Waits for the thread to say it is `done`: `usual` at most, or `muted` while an unmute is `owed`. False when it didn't
/// in that time; true also when it is gone without a word (it never started, or panicked).
fn wait_left(done: &Receiver<()>, owed: &AtomicBool, usual: Duration, muted: Duration) -> bool {
    let from = Instant::now();
    while let Err(RecvTimeoutError::Timeout) = done.recv_timeout(Duration::from_millis(20)) {
        let most = if owed.load(Ordering::SeqCst) {
            muted
        } else {
            usual
        };
        if from.elapsed() >= most {
            return false;
        }
    }
    true
}

impl Worker {
    /// `peak` is the meter thread's playback peak, read for the Music effect.
    pub fn start(peak: Peak, mut deliver: impl FnMut(ReadResult) + Send + 'static) -> Worker {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let (done_tx, done) = mpsc::channel::<()>();
        let leaving = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&leaving);
        let mute_switches = Arc::new(AtomicBool::new(false));
        let mutes = Arc::clone(&mute_switches);
        let notifications = Arc::new(AtomicBool::new(false));
        let notices = Arc::clone(&notifications);
        let owed = Arc::new(AtomicBool::new(false));
        let owes = Arc::clone(&owed);
        let spawned = thread::Builder::new()
            .name("g6-device".into())
            .spawn(move || {
                // `hidapi` is set up on this thread and stays here.
                let mut dev = RealDevice {
                    hid: None,
                    path: None,
                    read_presence: None,
                    held: None,
                    leaving: flag,
                    mute_switches: mutes,
                    notifications: notices,
                    owed: owes,
                    pending: None,
                    formats: Default::default(),
                    probe_ok: false,
                    probe_put_off: false,
                    mixer_why: None,
                    healer: g6_osaudio::clock::Healer::default(),
                };
                run(&mut dev, &rx, &peak, &mut deliver);
                drop(dev);
                let _ = done_tx.send(());
            });
        if let Err(e) = spawned {
            crate::log::report(&format!("the device worker did not start: {e}"));
        }
        Worker {
            tx: Some(tx),
            done: Some(done),
            leaving,
            mute_switches,
            notifications,
            owed,
            ended: true,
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
            mute_switches: Arc::new(AtomicBool::new(false)),
            notifications: Arc::new(AtomicBool::new(false)),
            owed: Arc::default(),
            ended: true,
        };
        (worker, rx)
    }

    #[cfg(test)]
    pub fn idle_with_completion() -> (Worker, Receiver<Cmd>, Sender<()>) {
        let (mut worker, commands) = Self::idle();
        let (done, stopped) = mpsc::channel();
        worker.done = Some(stopped);
        worker.ended = false;
        (worker, commands, done)
    }

    /// Whether playback is muted while the output is switched, from the next switch on (one already queued included).
    pub fn mute_switches(&self, on: bool) {
        self.mute_switches.store(on, Ordering::SeqCst);
    }

    pub fn notifications(&self, on: bool) {
        self.notifications.store(on, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub fn sends_notifications(&self) -> bool {
        self.notifications.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub fn mutes_switches(&self) -> bool {
        self.mute_switches.load(Ordering::SeqCst)
    }

    /// Hands a command to the worker. False when the worker is gone.
    pub fn ask(&self, cmd: Cmd) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(cmd).is_ok())
    }

    /// Let accepted writes finish, including a switch's temporary mute, and run the normal
    /// hang-up path to restore the lighting colour. The updater waits for this worker to finish.
    pub fn drain_for_update(&mut self) {
        self.tx = None;
    }

    pub fn update_drained(&mut self) -> bool {
        use mpsc::TryRecvError;
        if let Some(done) = &self.done
            && matches!(done.try_recv(), Err(TryRecvError::Empty))
        {
            return false;
        }
        self.ended |= self.done.take().is_some();
        self.ended
    }

    /// Hangs up on the worker as the window closes. A running effect puts its `restore` colour back first; this
    /// waits a short, bounded time for that and never for a status read: one under way stops asking at its next query
    /// (each waits up to 500 ms), so the thread reaches the hang-up and puts the colour back promptly. Playback muted
    /// for an output switch is unmuted in that time too; only while that is still to be made does it wait longer
    /// ([`STOP_MUTED`]). True when the thread is done: nothing of this copy writes to the G6 or its sound any more. A
    /// second call waits for nothing and says the same again.
    pub fn stop(&mut self) -> bool {
        self.leaving.store(true, Ordering::SeqCst);
        self.tx = None;
        if let Some(done) = self.done.take() {
            self.ended = wait_left(&done, &self.owed, STOP_WAIT, STOP_MUTED);
        }
        self.ended
    }
}

/// A window that goes without [`Worker::stop`] (a panic on its thread) waits for the thread all the same, so playback
/// is unmuted and the colour put back.
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The G6 through `g6-device`.
struct RealDevice {
    hid: Option<Hid>,
    /// The path the last lookup found, for the output query: it doesn't list the devices each time. Stale once the G6
    /// is unplugged; opening it then fails, which is no answer.
    path: Option<CString>,
    read_presence: Option<PresenceSample>,
    /// The handle an effect's frames go out on, held open between them (the CLI's `hold_hid_open`).
    held: Option<Handle>,
    /// `Worker::stop` was called: the window is closing.
    leaving: Arc<AtomicBool>,
    /// The window's setting ([`Worker::mute_switches`]).
    mute_switches: Arc<AtomicBool>,
    notifications: Arc<AtomicBool>,
    /// Shared with [`Worker::stop`], which waits for the unmute.
    owed: Arc<AtomicBool>,
    /// The output memory of the switch being sent, written once it went out.
    pending: Option<g6_device::PendingMemory>,
    /// The "Audio Quality" lists probed, by endpoint id.
    formats: g6_osaudio::FormatCache,
    /// A status has been delivered, so a list may now be probed (the first read goes out without waiting for it).
    probe_ok: bool,
    /// A read listed an endpoint's current format alone, its probe put off.
    probe_put_off: bool,
    /// Why the last mixer read gave none.
    mixer_why: Option<String>,
    /// Linux: a clock source that disagrees with Direct mode is set to match once per mismatch.
    healer: g6_osaudio::clock::Healer,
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
        self.path = None;
        self.read_presence = None;
        let found = self.hid()?.lookup().map_err(describe)?;
        self.read_presence = Some(PresenceSample {
            state: if found == Lookup::NoDevice {
                Presence::Absent
            } else {
                Presence::Listed
            },
            at: Instant::now(),
        });
        match found {
            Lookup::Found(path) => {
                self.path = Some(path.clone());
                Ok(path)
            }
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
        // A memory still held (a switch never settled) lets go of its lock first: asking again while holding it waits.
        self.pending = None;
        let (restore, pending) = g6_device::switch_output_memory(&path, before, target);
        self.pending = Some(pending);
        restore
    }

    fn leaving(&self) -> bool {
        self.leaving.load(Ordering::SeqCst)
    }

    fn listing(&mut self) -> Option<Listing> {
        match self.hid().ok()?.lookup() {
            Ok(Lookup::Found(path)) => {
                self.path = Some(path);
                Some(Listing::Ready)
            }
            Ok(found) => {
                self.path = None;
                Some(if found == Lookup::NoDevice {
                    Listing::Absent
                } else {
                    Listing::NoInterface
                })
            }
            Err(_) => None,
        }
    }

    fn notifications_enabled(&self) -> bool {
        self.notifications.load(Ordering::SeqCst)
    }

    fn read_presence(&self) -> Option<PresenceSample> {
        self.read_presence
    }

    fn output_now(&mut self) -> Option<Output> {
        let q = g6_proto::status::Q_OUTPUT;
        let r = match self.held.as_ref() {
            Some(d) => d.ask_within(q, HELD_WAIT),
            None => {
                let path = self.path.clone()?;
                self.hid().ok()?.ask(&path, q)
            }
        }?;
        Output::from_name(&g6_proto::status::parse_output(&r)?)
    }

    fn mutes_switches(&self) -> bool {
        self.mute_switches.load(Ordering::SeqCst)
    }

    fn playback_mute(&mut self, endpoint: Option<&str>) -> Result<(String, bool), String> {
        g6_osaudio::playback_mute(endpoint)
    }

    fn set_playback_mute(&mut self, endpoint: &str, muted: bool) -> Result<(), String> {
        g6_osaudio::set_endpoint_mute(g6_osaudio::Flow::Playback, Some(endpoint), muted)
    }

    fn mark_mute(&mut self, endpoint: &str) -> Result<(), String> {
        let path = crate::quiet::marker_path().ok_or("there is no settings folder")?;
        crate::quiet::mark(&path, endpoint)?;
        self.owed.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn unmark_mute(&mut self) -> bool {
        self.owed.store(false, Ordering::SeqCst);
        crate::quiet::marker_path().is_none_or(|path| crate::quiet::unmark(&path))
    }

    fn marked_mute(&mut self) -> Option<String> {
        let name = crate::quiet::marked(&crate::quiet::marker_path()?);
        self.owed.store(name.is_some(), Ordering::SeqCst);
        name
    }

    fn found_on(&mut self, now: Output) -> bool {
        // A memory still held lets go of its lock first, as in `output_memory`.
        self.pending = None;
        if let Some(path) = g6_device::output_memory_path() {
            match g6_device::note_output(&path, now) {
                Ok(changed) => return changed,
                Err(e) => crate::log::report(&format!("output settings not saved: {e}")),
            }
        }
        true
    }

    fn switch_unsure(&mut self) {
        if let Some(p) = self.pending.take()
            && let Err(e) = p.commit_unsure()
        {
            eprintln!("g6-gui: output settings not saved: {e}");
        }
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
        let s = self
            .hid()?
            .read_status_unless(&path, || leaving.load(Ordering::SeqCst));
        finished_read(s, self.leaving.load(Ordering::SeqCst))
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

    fn mixer_why(&mut self) -> Option<String> {
        self.mixer_why.clone()
    }

    fn follow_clock(&mut self, direct: bool) -> Result<(), g6_osaudio::clock::ClockError> {
        g6_osaudio::clock::follow(direct).map(|_| ())
    }

    fn hid_g6_count(&mut self) -> Option<usize> {
        self.hid().ok().and_then(|h| h.count().ok())
    }

    fn direct_mode_now(&mut self) -> Option<bool> {
        let path = self.path().ok()?;
        let r = self.hid().ok()?.ask(&path, g6_proto::status::Q_FLAGS)?;
        g6_proto::status::parse_mode_flags(&r).map(|f| f.direct_mode)
    }

    fn clock_item(&mut self) -> Option<String> {
        g6_osaudio::clock::read()?.ok().map(|c| c.item)
    }

    fn heal_clock(&mut self, direct: Option<bool>) -> Option<String> {
        // Direct mode unknown: nothing to match the clock to, and no amixer run for it.
        direct?;
        let Some(Ok(now)) = g6_osaudio::clock::read() else {
            return None;
        };
        let d = self.healer.after_read(direct, Some(&now.item))?;
        let g6s = self.hid_g6_count();
        let done = g6_osaudio::clock::guard(d, g6s, Some(d), Some(&now.item))
            .and_then(|()| g6_osaudio::clock::follow(d));
        let on = if d { "on" } else { "off" };
        let want = g6_osaudio::clock::item_for(d);
        match done {
            Ok(_) => {
                crate::log::append(&format!(
                    "the clock source was '{}' with Direct mode {on}: set to '{want}'",
                    now.item
                ));
                None
            }
            Err(e) => {
                let text = format!(
                    "The clock source is '{}' with Direct mode {on}, and it could not be set to '{want}' ({}).",
                    now.item, e.why
                );
                crate::log::append(&format!("{text} Not tried again until it changes."));
                // said once: the healer asks again only after the state changed
                Some(text)
            }
        }
    }

    fn mixer(&mut self) -> Option<MixerView> {
        let read = g6_osaudio::read_mixer_checked();
        self.mixer_why = read.as_ref().err().cloned();
        let Ok(mut v) = read.as_ref().map(MixerView::from_os) else {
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
const NO_ANSWER: &str = "The G6 was found but did not answer.";
/// Why a write after a failed output switch was not sent: it was meant for the output the switch was to enter.
pub const NOT_SENT_SWITCH: &str = "not sent: the output switch before it failed";
/// Followed by the output the G6 was last read on, for a write meant for the other one.
pub const NOT_SENT_REPORTS: &str = "not sent: the G6 reports ";
/// Followed by the output the G6 still reports after a switch that went out but didn't take.
pub const NOT_SENT_STILL: &str = "not sent: the G6 still reports ";
const NOT_SENT_LEAVING: &str = "not sent: the window is closing";

/// A read where nothing answered is not a status: the G6 was found but said nothing.
pub fn status_of(s: DeviceStatus) -> Result<DeviceStatus, String> {
    if s.firmware.is_none() && s.output.is_none() && s.sbx.is_none() {
        Err(NO_ANSWER.into())
    } else {
        Ok(s)
    }
}

/// A read the window's closing cut short (`left`) is no read: its unasked queries came back empty, and an output
/// switch under way must not keep those blanks as the settings of the output it leaves (`read_before`).
pub fn finished_read(s: DeviceStatus, left: bool) -> Result<DeviceStatus, String> {
    if left {
        return Err("The window is closing; the read was cut short.".into());
    }
    status_of(s)
}

fn describe(e: DeviceError) -> String {
    format!("The G6 could not be read: {e}")
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
