//! The write path on the UI side (step G3 of `doc/gui-plan.md`): intents in, worker commands out, read-backs
//! reconciled. No window and no thread here, so the tests drive it with a fake device.
//!
//! - **Intent:** one user action is one [`Setting`] and a [`Val`]; it becomes the CLI's action for that flag.
//! - **Pending:** what was asked for is shown until a read-back answers it ([`Desk::shown`]).
//! - **Throttle:** a slider being dragged sends at most one write per [`THROTTLE`]; the value in between waits, a newer
//!   one replaces it, and the release always sends the last value.
//! - **Reconcile:** a read-back equal to the pending value clears it with a toast ("SBX Surround set to 62 %"). A
//!   refused write, or a read-back with another value, drops the pending value, so the control springs back to what
//!   the device has, with an error toast. A side effect on another setting (turning off the last SBX effect turns SBX
//!   off) is just the read-back: nothing pending, nothing to reconcile.
//! - **Settle:** a read-back that leaves the setting unanswered (the G6 settling after an output switch) keeps the
//!   requested value pending and schedules reads at 1 s, 3 s and 7 s; at 8 s it stops and says once that the G6
//!   hasn't confirmed it. No "was not set" toast comes from silence.
//! - **Undo:** the last confirmed single setting, re-sent with the value from before as a new write.
//! - **Away:** a turn whose status read fails drops every pending value; the model says the G6 is away.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::intent::{Setting, Val};
use crate::model::{Conn, Model};
use crate::worker::{Cmd, ReadResult, Write, WriteOutcome};
use g6_proto::status::DeviceStatus;

/// The least time between two writes of a dragged slider (the mockup's figure; to tune on the device).
pub const THROTTLE: Duration = Duration::from_millis(80);

/// Where a value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// A click: a switch, a segment, a dropdown's choice. Sent at once.
    Click,
    /// A slider moving under the pointer. Throttled.
    Drag,
    /// The slider let go: its last value is sent.
    Release,
}

/// A value asked for and not yet read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub val: Val,
    /// The device's value before the gesture started, for Undo.
    pub before: Option<Val>,
    /// It is Undo re-sending an old value.
    pub undo: bool,
    /// Another control took over from this slider while its gesture was open: its answer says nothing about Undo,
    /// which keeps the step of the control that displaced it.
    pub displaced: bool,
}

/// The slider in hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    setting: Setting,
    /// When the last write of the drag went to the worker, and its value.
    sent: Option<(Instant, Val)>,
    /// A value that came too soon after the last write: sent when its time comes.
    waiting: Option<Val>,
    /// The read-back of the newest value came while the slider was still held (and was left for the release).
    read_back: bool,
}

/// What Undo would do: set `setting` back from `after` to `before`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Undo {
    pub setting: Setting,
    pub before: Val,
    pub after: Val,
}

/// A pending value whose read-back left the setting unanswered: follow-up reads at growing gaps, then one toast.
/// `start` is when the first read-back came back without an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settle {
    start: Instant,
    reads: u8,
}

/// When each follow-up read is due, counted from `start`: the gaps grow (1 s, then 2 s, then 4 s).
const SETTLE_AT: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(7),
];
/// When waiting longer stops being useful: the desk says once that the G6 hasn't confirmed the change.
const SETTLE_GIVE_UP: Duration = Duration::from_secs(8);

#[derive(Debug, Default)]
pub struct Desk {
    pub pending: BTreeMap<Setting, Pending>,
    held: Option<Held>,
    /// A drag's waiting value whose slider was left for another control before its time came: sent by the next
    /// `tick`, so the newest value of a slider is never lost.
    flush: Option<(Setting, Val)>,
    /// What the desk has to say that no call of the window caused (a flushed write that could not be built).
    notice: Option<Toast>,
    pub undo: Option<Undo>,
    /// The pending values a read left unanswered, with their follow-up schedule.
    settling: BTreeMap<Setting, Settle>,
    /// A read left values out and the window shows them kept from before: a quiet read again at this time, so what
    /// is on screen is soon the G6's own again.
    refresh_at: Option<Instant>,
    /// How many of those reads in a row have come back still leaving something out.
    refreshes: u8,
    /// A lighting effect is streaming: the quiet follow-up reads (`follow_up`) wait, since a status read stalls the
    /// frames. A write's own read-back is not one of them and still goes.
    hold: bool,
    /// A read-back's output was doubted (`doubt_output`): a read of its own, at this time, to settle it. It waits
    /// neither for a lighting effect nor for the quiet refreshes' count: the output switch must not stay wrong.
    output_check: Option<Instant>,
}

/// How many quiet reads a status that leaves values out gets before the kept values are left as they are.
const REFRESH_TRIES: u8 = 3;

/// The toast after a write: what happened, worded for a person, and the setting it is about. A second toast about
/// the same setting replaces the first in place; one about nothing (a read, a general refusal) stands on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub text: String,
    pub setting: Option<Setting>,
}

impl Toast {
    /// A toast not about one setting.
    pub fn plain(text: impl Into<String>) -> Toast {
        Toast {
            text: text.into(),
            setting: None,
        }
    }

    /// A toast about what was done to one setting.
    pub fn about(setting: Setting, text: impl Into<String>) -> Toast {
        Toast {
            text: text.into(),
            setting: Some(setting),
        }
    }
}

impl From<String> for Toast {
    fn from(text: String) -> Toast {
        Toast::plain(text)
    }
}

impl From<&str> for Toast {
    fn from(text: &str) -> Toast {
        Toast::plain(text)
    }
}

impl Desk {
    /// The model as drawn: the device's values with the pending ones over them.
    pub fn shown(&self, m: &Model) -> Model {
        let mut out = m.clone();
        for (s, p) in &self.pending {
            s.put(p.val, &mut out);
        }
        out
    }

    /// The slider being dragged, if any.
    pub fn dragging(&self) -> Option<Setting> {
        self.held.map(|h| h.setting)
    }

    /// The window stopped a drag without a release (a colour picker closed under the marker it held): a value that
    /// was waiting out the throttle is dropped, so it cannot go out after the fact and overwrite what went since.
    pub fn abandon(&mut self, s: Setting) {
        if self.held.is_some_and(|h| h.setting == s) {
            self.held = None;
        }
        if self.flush.is_some_and(|(fs, _)| fs == s) {
            self.flush = None;
        }
    }

    /// A user action. Returns the command for the worker, if one is to go now, or the reason nothing can be sent.
    pub fn intent(
        &mut self,
        m: &Model,
        s: Setting,
        v: Val,
        phase: Phase,
        now: Instant,
    ) -> Result<Option<Cmd>, Toast> {
        self.intent_as(m, s, v, phase, now, false)
    }

    fn intent_as(
        &mut self,
        m: &Model,
        s: Setting,
        v: Val,
        phase: Phase,
        now: Instant,
        undo: bool,
    ) -> Result<Option<Cmd>, Toast> {
        if m.conn != Conn::Connected || !m.have_status {
            self.held = None;
            self.flush = None;
            return Err(Toast::about(
                s,
                "The G6 is not connected, so nothing was changed.",
            ));
        }
        // The target is built now, so a value that can't be written is said at once and never shown as pending.
        s.target(v, &self.shown(m))
            .map_err(|e| Toast::about(s, e))?;
        if phase == Phase::Click && !self.pending.contains_key(&s) && s.current(m) == Some(v) {
            return Ok(None);
        }
        // A press (or a release) that leaves the value where it is writes nothing: a dial or a slider taken where it
        // stands and let go without a move sends nothing, and keeps the Undo there was. Once a drag has written, the
        // release always goes.
        let unmoved = !self.pending.contains_key(&s)
            && s.current(m) == Some(v)
            && !self
                .held
                .is_some_and(|h| h.setting == s && (h.sent.is_some() || h.waiting.is_some()));
        if unmoved && matches!(phase, Phase::Drag | Phase::Release) {
            self.held = (phase == Phase::Drag).then_some(Held {
                setting: s,
                sent: None,
                waiting: None,
                read_back: false,
            });
            return Ok(None);
        }
        let before = self
            .pending
            .get(&s)
            .map_or_else(|| s.current(m), |p| p.before);
        self.pending.insert(
            s,
            Pending {
                val: v,
                before,
                undo,
                displaced: false,
            },
        );
        // A new value replaces whatever the last one was waiting for.
        self.settling.remove(&s);
        if self.flush.is_some_and(|(fs, _)| fs == s) {
            self.flush = None;
        }
        // A drag of another setting is left behind (or a click ends it): what it still had waiting goes first.
        if let Some(h) = self.held
            && h.setting != s
            && let Some(p) = self.pending.get_mut(&h.setting)
        {
            p.displaced = true;
            if let Some(w) = h.waiting {
                self.flush = Some((h.setting, w));
            } else {
                // Nothing waiting: its last write is on its way, and a follow-up read settles it if its own
                // read-back is not taken (it was skipped while the slider was held).
                self.settling.entry(h.setting).or_insert(Settle {
                    start: now,
                    reads: 0,
                });
            }
        }
        match phase {
            Phase::Click => {
                self.held = None;
                self.send(m, s, v).map(Some)
            }
            Phase::Drag => {
                let held = match self.held {
                    Some(h) if h.setting == s => h,
                    _ => Held {
                        setting: s,
                        sent: None,
                        waiting: None,
                        read_back: false,
                    },
                };
                self.held = Some(Held {
                    read_back: false,
                    ..held
                });
                let due = held.sent.is_none_or(|(at, _)| now >= at + THROTTLE);
                if due {
                    self.sent_now(s, v, now);
                    self.send(m, s, v).map(Some)
                } else {
                    if let Some(h) = &mut self.held {
                        h.waiting = Some(v);
                    }
                    Ok(None)
                }
            }
            Phase::Release => {
                // The last value always goes, even when the drag sent it already: its read-back settles the control.
                self.held = None;
                self.send(m, s, v).map(Some)
            }
        }
    }

    fn sent_now(&mut self, s: Setting, v: Val, now: Instant) {
        if let Some(h) = &mut self.held
            && h.setting == s
        {
            h.sent = Some((now, v));
            h.waiting = None;
        }
    }

    fn send(&self, m: &Model, s: Setting, v: Val) -> Result<Cmd, Toast> {
        let target = s
            .target(v, &self.shown(m))
            .map_err(|e| Toast::about(s, e))?;
        Ok(Cmd::Write(Write {
            setting: s,
            val: v,
            target,
        }))
    }

    /// When the waiting value of a drag is due, for the window's timer.
    pub fn due(&self) -> Option<Instant> {
        if self.flush.is_some() {
            return Some(Instant::now());
        }
        let h = self.held?;
        h.waiting?;
        Some(h.sent.map_or_else(Instant::now, |(at, _)| at + THROTTLE))
    }

    /// The waiting value of a drag, once its time has come.
    pub fn tick(&mut self, m: &Model, now: Instant) -> Option<Cmd> {
        if let Some((s, v)) = self.flush.take() {
            if m.conn != Conn::Connected {
                self.pending.remove(&s);
                return None;
            }
            return match self.send(m, s, v) {
                Ok(c) => Some(c),
                Err(t) => {
                    self.pending.remove(&s);
                    self.notice = Some(t);
                    None
                }
            };
        }
        let h = self.held?;
        let v = h.waiting?;
        if h.sent.is_some_and(|(at, _)| now < at + THROTTLE) {
            return None;
        }
        self.sent_now(h.setting, v, now);
        self.send(m, h.setting, v).ok()
    }

    /// A toast the desk left for the window (`tick` can only return a command).
    pub fn take_notice(&mut self) -> Option<Toast> {
        self.notice.take()
    }

    /// The gesture of a slider moved by keys ends (a key came up, or the keyboard left it). A value still waiting
    /// goes now as the release; otherwise nothing is written again: the last write stands, and when its read-back
    /// already came (it was left for this moment) it is settled here, else the worker's read-back or a follow-up read
    /// settles it. A tap is one write, not two.
    pub fn end_gesture(
        &mut self,
        m: &mut Model,
        s: Setting,
        now: Instant,
    ) -> (Option<Cmd>, Option<Toast>) {
        let Some(h) = self.held.filter(|h| h.setting == s) else {
            return (None, None);
        };
        self.held = None;
        if let Some(v) = h.waiting {
            return match self.send(m, s, v) {
                Ok(c) => (Some(c), None),
                Err(t) => {
                    self.pending.remove(&s);
                    (None, Some(t))
                }
            };
        }
        let Some(p) = self.pending.get(&s).copied() else {
            return (None, None);
        };
        if h.read_back {
            let (mut good, mut bad) = (None, None);
            self.answer(m, s, p, now, &mut good, &mut bad);
            return (None, bad.or(good));
        }
        self.settling.entry(s).or_insert(Settle {
            start: now,
            reads: 0,
        });
        (None, None)
    }

    /// Ctrl+Z: the last confirmed setting goes back to the value it had, as a new write.
    pub fn undo(&mut self, m: &Model, now: Instant) -> Result<Option<Cmd>, Toast> {
        let Some(u) = self.undo.take() else {
            return Err(Toast::plain("Nothing to undo."));
        };
        if u.setting.current(m) != Some(u.after) {
            return Err(Toast::about(
                u.setting,
                format!(
                    "{} has changed since, so there is nothing to undo.",
                    u.setting.label()
                ),
            ));
        }
        self.intent_as(m, u.setting, u.before, Phase::Click, now, true)
    }

    /// A read-back right after a write of another setting (an SBX level, say) cannot move the output on its own: the
    /// G6 can answer the output query wrongly while it settles, and the output switch then flickered. Such an answer
    /// is taken as unanswered, so the output shown stays and a read of its own (`output_check`), which carries no write,
    /// decides. A read the user asked for is always believed. True when the output was doubted.
    fn doubt_output(&self, m: &Model, s: &mut DeviceStatus, writes: &[WriteOutcome]) -> bool {
        let output_asked = self.pending.contains_key(&Setting::Output)
            || writes.iter().any(|w| w.setting == Setting::Output);
        // Only a HID write can leave the G6 settling; a Windows mixer write does not touch it.
        let hid = writes.iter().any(|w| !w.setting.is_mixer());
        if m.have_status
            && hid
            && !output_asked
            && m.status.output.is_some()
            && s.output.is_some()
            && s.output != m.status.output
        {
            s.output = None;
            return true;
        }
        false
    }

    /// A turn of the worker came back: the model takes the read, and each write is settled against it. Returns the
    /// toast to show, if any (an error wins over a confirmation). A read-back that leaves a setting unanswered keeps
    /// its requested value pending and schedules follow-up reads (`follow_up`); nothing is said until one answers.
    pub fn reconcile(&mut self, m: &mut Model, r: ReadResult, now: Instant) -> Option<Toast> {
        let why = r.status.as_ref().err().cloned();
        let wrote = !r.writes.is_empty();
        let about = r.writes.first().map(|w| w.setting);
        let mut status = r.status;
        if let Ok(s) = status.as_mut()
            && !r.user
            && self.doubt_output(m, s, &r.writes)
        {
            self.output_check = Some(now + SETTLE_AT[0]);
        }
        m.apply(status, r.mixer);
        if let Some(why) = why {
            let had = !self.pending.is_empty();
            self.pending.clear();
            self.held = None;
            self.flush = None;
            self.settling.clear();
            return if wrote || had {
                Some(Toast {
                    text: format!("The G6 is not connected, so the change was not made. {why}"),
                    setting: about,
                })
            } else {
                // A read the user asked for: its answer is the reason.
                r.user.then(|| Toast::plain(why))
            };
        }
        if !m.stale {
            self.refresh_at = None;
            self.refreshes = 0;
        } else if self.refresh_at.is_none() && self.refreshes < REFRESH_TRIES {
            self.refresh_at = Some(now + SETTLE_AT[0] * (1 << self.refreshes));
        }
        let mut good = None;
        let mut bad = None;
        for w in r.writes {
            let Some(p) = self.pending.get(&w.setting).copied() else {
                continue;
            };
            // A newer value was asked for since this one was sent: it is still on its way.
            if p.val != w.val {
                continue;
            }
            if let Err(e) = w.result {
                let label = w.setting.label();
                self.pending.remove(&w.setting);
                self.settling.remove(&w.setting);
                bad = Some(Toast::about(
                    w.setting,
                    format!("{label} was not changed: {e}"),
                ));
                continue;
            }
            if self.dragging() == Some(w.setting) {
                // The drag goes on; its release settles it.
                if let Some(h) = &mut self.held {
                    h.read_back = true;
                }
                continue;
            }
            self.answer(m, w.setting, p, now, &mut good, &mut bad);
        }
        // A follow-up read carries no writes: it is here to answer the values still settling.
        self.settle_unanswered(m, now, &mut good, &mut bad);
        if r.user && bad.is_none() && good.is_none() {
            good = Some(Toast::plain("Status read from the G6."));
        }
        bad.or(good)
    }

    /// One pending value against the model: confirmed, refused, or still unanswered. A readable setting the G6 did
    /// not answer for stays pending and starts (or keeps) its follow-up schedule; no toast is made for that.
    fn answer(
        &mut self,
        m: &mut Model,
        s: Setting,
        p: Pending,
        now: Instant,
        good: &mut Option<Toast>,
        bad: &mut Option<Toast>,
    ) {
        match s.confirmed(p.val, m) {
            Some(true) => {
                self.pending.remove(&s);
                self.settling.remove(&s);
                // Back where it started (dragged away and back): nothing changed, so nothing to say or undo.
                if p.before != Some(p.val) {
                    *good = Some(Toast::about(s, confirmation(s, p.val, p.undo, false)));
                    self.remember(s, p, p.val);
                }
            }
            None if s.unreadable() => {
                s.put(p.val, m);
                self.pending.remove(&s);
                self.settling.remove(&s);
                *good = Some(Toast::about(s, confirmation(s, p.val, p.undo, true)));
                self.remember(s, p, p.val);
            }
            None => {
                self.settling.entry(s).or_insert(Settle {
                    start: now,
                    reads: 0,
                });
            }
            Some(false) => {
                let has = s
                    .current(m)
                    .map_or_else(|| "something else".into(), |c| s.text(c));
                let who = if s.is_mixer() {
                    "Windows has"
                } else {
                    "the G6 has"
                };
                self.pending.remove(&s);
                self.settling.remove(&s);
                *bad = Some(Toast::about(
                    s,
                    format!(
                        "{} was not set to {}: {who} {has}.",
                        s.label(),
                        s.text(p.val)
                    ),
                ));
            }
        }
    }

    /// Re-checks every value still waiting for an answer against a read that just came in.
    fn settle_unanswered(
        &mut self,
        m: &mut Model,
        now: Instant,
        good: &mut Option<Toast>,
        bad: &mut Option<Toast>,
    ) {
        for s in self.settling.keys().copied().collect::<Vec<_>>() {
            if self.dragging() == Some(s) {
                continue;
            }
            let Some(p) = self.pending.get(&s).copied() else {
                self.settling.remove(&s);
                continue;
            };
            self.answer(m, s, p, now, good, bad);
        }
    }

    /// When a follow-up read (or the give-up) is due, for the window's timer. `None` when nothing is settling, so an
    /// idle window waits for an event.
    pub fn settle_due(&self) -> Option<Instant> {
        // Only the quiet refresh waits for an effect; the settle reads after the user's own writes and their
        // give-up run on.
        let mut due: Option<Instant> = self.refresh_at.filter(|_| !self.hold);
        if let Some(at) = self.output_check {
            due = Some(due.map_or(at, |d| d.min(at)));
        }
        for st in self.settling.values() {
            if let Some(at) = SETTLE_AT.get(usize::from(st.reads)) {
                let at = st.start + *at;
                due = Some(due.map_or(at, |d| d.min(at)));
            }
            let at = st.start + SETTLE_GIVE_UP;
            due = Some(due.map_or(at, |d| d.min(at)));
        }
        due
    }

    /// Whether the quiet refresh reads wait: true while a lighting effect runs. Going on, nothing is dropped, only
    /// waited out; going off, a refresh that was waiting is read once, now (`Some(Read)`). The settle reads after the
    /// user's own writes are not held at all.
    pub fn hold_reads(&mut self, hold: bool) -> Option<Cmd> {
        if self.hold == hold {
            return None;
        }
        self.hold = hold;
        if hold {
            return None;
        }
        let refresh = self.refresh_at.take().is_some();
        if refresh {
            self.refreshes += 1;
        }
        refresh.then_some(Cmd::Read { user: false })
    }

    /// The follow-up read when one is due now: one read serves every setting that is waiting. `None` before its time.
    pub fn follow_up(&mut self, now: Instant) -> Option<Cmd> {
        let mut due = false;
        if self.output_check.is_some_and(|at| now >= at) {
            self.output_check = None;
            due = true;
        }
        if !self.hold && self.refresh_at.is_some_and(|at| now >= at) {
            self.refresh_at = None;
            self.refreshes += 1;
            due = true;
        }
        for st in self.settling.values_mut() {
            if let Some(at) = SETTLE_AT.get(usize::from(st.reads))
                && now >= st.start + *at
            {
                st.reads += 1;
                due = true;
            }
        }
        due.then_some(Cmd::Read { user: false })
    }

    /// The G6 stayed silent past the last follow-up: drop the pending value and say so once. What the device last
    /// reported stays on screen; when it never reported one, the value that was asked for stands.
    pub fn timed_out(&mut self, m: &mut Model, now: Instant) -> Option<Toast> {
        let due: Vec<Setting> = self
            .settling
            .iter()
            .filter(|(_, st)| now >= st.start + SETTLE_GIVE_UP)
            .map(|(s, _)| *s)
            .collect();
        let mut toast = None;
        for s in due {
            self.settling.remove(&s);
            let Some(p) = self.pending.remove(&s) else {
                continue;
            };
            if s.current(m).is_none() {
                s.put(p.val, m);
            }
            toast = Some(Toast::about(
                s,
                format!("{}: the G6 hasn't confirmed the change yet.", s.label()),
            ));
        }
        toast
    }

    fn remember(&mut self, s: Setting, p: Pending, after: Val) {
        if p.displaced {
            return;
        }
        self.undo = match p.before {
            Some(before) if s.undoable() && !p.undo && before != after => Some(Undo {
                setting: s,
                before,
                after,
            }),
            // Undoing is not undone again; a setting without Undo leaves none behind.
            _ => None,
        };
    }
}

/// "SBX Surround set to 62 %", "Direct mode turned on", with "Undone:" before an Undo and the Ctrl+Z hint after a
/// change that can be undone. `unread`: the G6 didn't say what it has now.
fn confirmation(s: Setting, v: Val, undo: bool, unread: bool) -> String {
    let mut what = match v {
        Val::On(true) => format!("{} turned on", s.label()),
        Val::On(false) => format!("{} turned off", s.label()),
        Val::Int(_) => format!("{} set to {}", s.label(), s.text(v)),
    };
    if unread {
        what.push_str(" (not read back: the G6 doesn't report it)");
    }
    if undo {
        format!("Undone: {what}.")
    } else if s.undoable() {
        format!("{what}. Ctrl+Z undoes it.")
    } else {
        format!("{what}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::OsWrite;
    use crate::sample::Sample;
    use crate::worker::{Device, Queue, serve};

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
        /// The next reads leave the output out, as the G6 does while it settles after a switch.
        silent_output: usize,
        /// The next reads answer the other output, as a G6 settling after a write might.
        wrong_output: usize,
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
                silent_output: 0,
                wrong_output: 0,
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
        fn send(&mut self, w: &Write, reports: &[HidReport]) -> Result<(), String> {
            if let Some(e) = self.fail() {
                return Err(e);
            }
            self.sent.extend_from_slice(reports);
            self.writes.push((w.setting, w.val));
            if !self.stubborn {
                let mut m = Model::with_status(self.status.clone(), self.mixer.clone());
                w.setting.put(w.val, &mut m);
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
                w.setting.put(w.val, &mut m);
                self.mixer = m.mixer;
            }
            Ok(())
        }
        fn frame(&mut self, _r: &[HidReport]) -> Result<(), String> {
            Ok(())
        }
        fn end_frames(&mut self) {}
        fn read(&mut self) -> Result<DeviceStatus, String> {
            if self.gone {
                Err("No G6 could be found.".into())
            } else {
                let mut s = self.status.clone();
                if self.silent_output > 0 {
                    self.silent_output = self.silent_output.saturating_sub(1);
                    s.output = None;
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
            let r = serve(&mut self.dev, &q);
            self.toast = self.desk.reconcile(&mut self.m, r, self.t).map(|t| t.text);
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
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/vectors/writes.json"),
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
            writes: Vec::new(),
            effect_ended: None,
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
            writes: Vec::new(),
            effect_ended: None,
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
                after: Val::Int(7)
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
        let s = Setting::EffectLevel(0);
        let was = rig.m.status.output.clone();
        let other = if was.as_deref() == Some("Speakers") {
            "Headphones"
        } else {
            "Speakers"
        };
        rig.dev.status.output = Some(other.into());
        rig.click(s, Val::Int(30));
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
    use crate::kit::{Hit, Why};
    use crate::levels::Meters;
    use crate::model::Page;
    use crate::pick::{self, ColourPick, Press};
    use crate::prefs::Prefs;
    use mdshared_text::Bitmap;
    use mdshared_ui::colour_picker::Outcome as ColourOutcome;
    use mdshared_ui::gfx::{Gfx, Painter};
    use mdshared_ui::keys::{KeyName, Mods};

    fn draw_page(m: &Model, page: Page, fx: &mut Fx) -> FrameOut {
        draw_page_gear(m, page, fx, None)
    }

    fn draw_page_gear(m: &Model, page: Page, fx: &mut Fx, gear: Option<u8>) -> FrameOut {
        let prefs = Prefs::default();
        let mut bmp = Bitmap::new(1100, 2400);
        let mut gfx = Gfx::new();
        let meters = Meters::none();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let input = FrameIn {
            gear,
            model: m,
            prefs: &prefs,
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
            Hit::Set(s, _) | Hit::Slide(s) | Hit::Tone(s) | Hit::Handle(s) | Hit::Open(s) => {
                Some(s)
            }
            _ => None,
        }
    }

    #[test]
    fn every_setting_has_a_live_control_and_the_rest_say_why_not() {
        // Music runs in the busy sample (its colour switch is live); the period's buttons need Pulsate or Cycle.
        let busy = Sample::Busy.model();
        let mut pulsing = Sample::Busy.model();
        pulsing.effect = Some(g6_proto::effects::Effect::Pulsate);
        // An endpoint that is already the default has nothing to write (Why::AlreadyDefault).
        if let Some(mx) = pulsing.mixer.as_mut() {
            mx.defaults = [Some((false, false)); crate::model::OS_ENDPOINTS];
        }
        let mut live = std::collections::HashSet::new();
        let mut why = std::collections::HashSet::new();
        for m in [&busy, &pulsing] {
            // Each endpoint's Windows settings show under its row while its gear is open.
            let gears =
                std::iter::once(None).chain((0..crate::model::OS_ENDPOINTS as u8).map(Some));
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
        for s in Setting::all() {
            assert!(live.contains(&s), "{s:?} has no control");
        }
        // Windows' volumes and mutes and the speaker setup stay read only.
        for w in [Why::Windows, Why::SpeakerSetup, Why::AlreadyDefault] {
            assert!(why.contains(&w), "{w:?}");
        }
    }

    /// The speaker test has a button per speaker of Windows' setup (5.1 in the busy sample) and one for all; the
    /// Recording page has Voice Morph's Test; the Lighting page saves swatches and profiles and applies saved ones.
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
            Job::ApplyLighting(0),
            Job::DeleteLighting(0),
        ] {
            assert!(light.contains(&j), "{j:?}");
        }
    }

    #[test]
    fn the_mixer_strips_write_windows_and_the_lower_row_writes_hid() {
        let m = Sample::Busy.model();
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

    /// The Lighting page's effect segment is the window's own stream: live with the G6 there, inert with the reason
    /// when it is away or still being read. Music's colour switch is live only while Music runs.
    #[test]
    fn the_lighting_effects_are_live_with_the_g6_and_music_s_switch_waits_for_music() {
        // Music running: every choice of the segment writes, and the colour switch is live just below it.
        let music = Sample::Busy.model();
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
        let mut idle = Sample::Busy.model();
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
            let mut m = Sample::Busy.model();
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
            self.rig.desk.abandon(Setting::Colour);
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
}
