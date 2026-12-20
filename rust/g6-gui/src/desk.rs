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
//! - **Profile:** a loaded settings profile ([`Desk::load_profile`]) is many writes at once: every value is checked
//!   before the first goes, each is pending like a click's, and the load is said once, when the last is answered.
//!   It leaves no Undo step, as an SBX profile or an EQ preset doesn't.
//! - **Outside:** the G6 switched its output by something else than this window (`ReadResult::outside`: its headphone
//!   jack, SBC). A slider in hand that belongs to the output left is let go without a write, an Undo step of that
//!   output goes, and it is said once. Nothing is written to the G6 on its account.
//! - **Away:** a turn whose status read fails drops every pending value; the model says the G6 is away.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::intent::{Setting, Val};
use crate::model::{Conn, Model};
use crate::worker::{Cmd, ReadResult, Write, WriteOutcome};
use g6_proto::model::Output;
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
    /// For a setting the G6 keeps per output (SBX switches, EQ): the output it was sent on, so a read of the other
    /// output never judges it.
    pub on: Option<Output>,
    /// One of a loaded profile's writes: answered with the profile as a whole, and no Undo step.
    pub batch: bool,
    /// Its write came back sent: only then can a read of another output leave it unconfirmed. One still on its way
    /// waits for its own outcome (the worker refuses it if the G6 is on the other output).
    pub out: bool,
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
    pub on: Option<Output>,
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
    /// Linux: a Direct mode change the G6 did not confirm left the clock source alone; a read of its own, at this time,
    /// lets the worker's heal set it once Direct mode reads back (a turn with the write never heals).
    clock_check: Option<Instant>,
    /// The profile being loaded: its name and the values still to be answered.
    profile: Option<ProfileLoad>,
}

/// A loaded profile's writes on their way: what is left to answer, and how the answered ones went.
#[derive(Clone, Debug, Default)]
struct ProfileLoad {
    name: String,
    /// Every setting it sends, so their own confirmations give way to the profile's.
    all: std::collections::BTreeSet<Setting>,
    left: BTreeMap<Setting, Val>,
    set: usize,
    not_set: usize,
}

/// What a read the user asked for says when there is nothing else to say.
const STATUS_READ: &str = "Status read from the G6.";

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
    /// The value it held is no longer pending either: the pending value goes back to the drag's last write, or away
    /// when nothing of the drag went. Its read-back may have come and gone already, so a follow-up read from `now`
    /// settles it.
    pub fn abandon(&mut self, s: Setting, now: Instant) {
        if let Some(h) = self.held.filter(|h| h.setting == s) {
            self.held = None;
            match h.sent {
                Some((_, v)) => {
                    if let Some(p) = self.pending.get_mut(&s) {
                        p.val = v;
                        p.out = true;
                        self.settling.entry(s).or_insert(Settle {
                            start: now,
                            reads: 0,
                        });
                    }
                }
                None => {
                    self.pending.remove(&s);
                }
            }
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
        let changing_output =
            per_output(s) && self.output_meant(m) != crate::facts::output_of(&m.status);
        if !changing_output
            && phase == Phase::Click
            && !self.pending.contains_key(&s)
            && s.current(m) == Some(v)
        {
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
        let on = self.sent_on(m, s);
        let before = self
            .pending
            .get(&s)
            .filter(|p| p.on == on)
            .map_or_else(|| s.current(m), |p| p.before);
        self.pending.insert(
            s,
            Pending {
                val: v,
                before,
                undo,
                displaced: false,
                on,
                out: false,
                batch: false,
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
            on: self.pending.get(&s).and_then(|p| p.on),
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

    /// Before an output switch: a value kept per output that still waits (a drag's throttled value, by pointer or by
    /// keys, or one left to flush) goes now, ahead of the switch, so it lands on the output it was set on.
    pub fn before_switch(&mut self, m: &Model, now: Instant) -> Option<Cmd> {
        if let Some((s, v)) = self.flush.filter(|(s, _)| per_output(*s)) {
            self.flush = None;
            return self.send_or_drop(m, s, v);
        }
        let h = self.held.filter(|h| per_output(h.setting))?;
        let v = h.waiting?;
        self.sent_now(h.setting, v, now);
        self.send_or_drop(m, h.setting, v)
    }

    /// The write of `v`, or, when it can't be built, its pending value dropped and the reason left as a notice.
    fn send_or_drop(&mut self, m: &Model, s: Setting, v: Val) -> Option<Cmd> {
        match self.send(m, s, v) {
            Ok(c) => Some(c),
            Err(t) => {
                self.pending.remove(&s);
                self.notice = Some(t);
                None
            }
        }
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

    /// A settings profile's values (`intent::profile_intents`, in the command line's order) as writes for the worker.
    /// Every value is checked before the first is sent: one that can't be written refuses the whole profile, which
    /// then writes nothing. A value the G6 already reports is not sent again. The writes go as clicks would (each
    /// pending until its read-back, a setting kept per output only on the output in use), and the profile is said
    /// once the last is answered. An empty list means nothing needed to change.
    pub fn load_profile(
        &mut self,
        m: &Model,
        name: &str,
        values: &[(Setting, Val)],
    ) -> Result<Vec<Cmd>, Toast> {
        if m.conn != Conn::Connected || !m.have_status {
            return Err(Toast::plain(
                "The G6 is not connected, so the profile was not loaded.",
            ));
        }
        let shown = self.shown(m);
        for (s, v) in values {
            s.target(*v, &shown).map_err(|e| {
                Toast::plain(format!("{name} was not loaded, nothing was changed: {e}"))
            })?;
        }
        // A gesture in hand is over: the profile takes its settings.
        self.held = None;
        self.flush = None;
        self.undo = None;
        let mut load = ProfileLoad {
            name: name.to_string(),
            ..ProfileLoad::default()
        };
        let mut cmds = Vec::new();
        let switching = self.output_meant(m) != crate::facts::output_of(&m.status);
        let needs_write =
            |s: Setting, v| (switching && per_output(s)) || s.confirmed(v, m) != Some(true);
        let changed = |s: Setting, v| self.pending.contains_key(&s) || needs_write(s, v);
        let linked = |s| {
            matches!(
                s,
                Setting::EffectOn(_) | Setting::Sbx | Setting::ScoutMode | Setting::Eq
            )
        };
        let linked_changed = values.iter().any(|&(s, v)| linked(s) && changed(s, v));
        let smart_changed = values
            .iter()
            .any(|&(s, v)| s == Setting::SmartMode && changed(s, v));
        for &(s, v) in values {
            let affected = (linked_changed && linked(s))
                || (smart_changed
                    && s == Setting::EffectLevel(
                        g6_proto::model::SbxControl::SmartVolume.index() as u8
                    ));
            if !affected && !self.pending.contains_key(&s) && !needs_write(s, v) {
                continue;
            }
            let on = self.sent_on(m, s);
            let before = self
                .pending
                .get(&s)
                .filter(|p| p.on == on)
                .map_or_else(|| s.current(m), |p| p.before);
            self.pending.insert(
                s,
                Pending {
                    val: v,
                    before,
                    undo: false,
                    displaced: false,
                    on,
                    out: false,
                    batch: true,
                },
            );
            self.settling.remove(&s);
            load.left.insert(s, v);
            load.all.insert(s);
            cmds.push(self.send(m, s, v)?);
        }
        self.profile = (!cmds.is_empty()).then_some(load);
        Ok(cmds)
    }

    /// The loaded profile's values that are no longer pending are answered: set when the model has them now. Once
    /// the last is answered, what to say about the profile.
    fn profile_progress(&mut self, m: &Model) -> Option<Toast> {
        let load = self.profile.as_mut()?;
        let answered: Vec<(Setting, Val)> = load
            .left
            .iter()
            .filter(|(s, _)| !self.pending.get(s).is_some_and(|p| p.batch))
            .map(|(s, v)| (*s, *v))
            .collect();
        for (s, v) in answered {
            load.left.remove(&s);
            if s.current(m) == Some(v) {
                load.set += 1;
            } else {
                load.not_set += 1;
            }
        }
        if !load.left.is_empty() {
            return None;
        }
        let load = self.profile.take()?;
        let n = |k: usize| {
            if k == 1 {
                "1 setting".to_string()
            } else {
                format!("{k} settings")
            }
        };
        Some(Toast::plain(if load.not_set == 0 {
            format!("Loaded {}: {} set.", load.name, n(load.set))
        } else {
            format!(
                "Loaded {}: {} set, {} not.",
                load.name,
                n(load.set),
                load.not_set
            )
        }))
    }

    /// Ctrl+Z: the last confirmed setting goes back to the value it had, as a new write.
    pub fn undo(&mut self, m: &Model, now: Instant) -> Result<Option<Cmd>, Toast> {
        let Some(u) = self.undo.take() else {
            return Err(Toast::plain("Nothing to undo."));
        };
        if u.on.is_some() && u.on != self.output_meant(m) {
            self.undo = Some(u);
            return Err(Toast::plain("Nothing to undo on this output."));
        }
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
        // Only a HID write can leave the G6 settling: a Windows mixer write does not touch it, nor one never sent.
        let hid = writes.iter().any(|w| !w.setting.is_mixer() && !w.unsent());
        if m.have_status
            && hid
            && !output_asked
            && m.status.output.is_some()
            && s.output.is_some()
            && s.output != m.status.output
        {
            s.output = None;
            // Whose values these are is as doubtful: they answer nothing that was asked for the output shown.
            s.sbx = None;
            s.sbx_enabled = None;
            s.scout_mode = None;
            s.smart_volume_mode = None;
            s.eq_enabled = None;
            s.eq_preamp_db = None;
            s.eq_bands_db = None;
            return true;
        }
        false
    }

    /// The output a write of `s` asked for now goes out on: none for a setting not kept per output; else the output
    /// a pending switch goes to (it is sent first), or the one in use.
    fn sent_on(&self, m: &Model, s: Setting) -> Option<Output> {
        if !per_output(s) {
            return None;
        }
        self.output_meant(m)
    }

    /// The output a turn shows the G6 on: the read's, or, when the read gave none, that of a switch this turn sent.
    fn shown_on(r: &ReadResult) -> Option<Output> {
        match &r.status {
            Ok(s) if s.output.is_some() => s.output.as_deref().and_then(Output::from_name),
            _ => r
                .writes
                .iter()
                .rev()
                .find(|w| w.setting == Setting::Output && w.result.is_ok())
                .and_then(|w| output_of_val(w.val)),
        }
    }

    /// A turn of the worker came back: the model takes the read, and each write is settled against it. Returns the
    /// toast to show, if any (an error wins over a confirmation). A read-back that leaves a setting unanswered keeps
    /// its requested value pending and schedules follow-up reads (`follow_up`); nothing is said until one answers.
    /// A value kept per output that is still waiting when the G6 shows the other output is dropped, unjudged.
    pub fn reconcile(&mut self, m: &mut Model, mut r: ReadResult, now: Instant) -> Option<Toast> {
        // An output the worker has settled on is not doubted again.
        if let Ok(s) = r.status.as_mut()
            && !r.user
            && r.outside.is_none()
            && self.doubt_output(m, s, &r.writes)
        {
            self.output_check = Some(now + SETTLE_AT[0]);
        }
        let meant = self.output_meant(m);
        let before = crate::facts::output_of(&m.status);
        let was = before.filter(|_| m.conn == Conn::Connected);
        // A switch of our own still to be answered is said as that.
        let outside = r.outside.filter(|o| {
            was.is_some_and(|w| w != *o) && !self.pending.contains_key(&Setting::Output)
        });
        if let Some(o) = r.outside {
            self.leave_output(o, before);
        }
        let shown = Self::shown_on(&r);
        for w in r.writes.iter().filter(|w| w.result.is_ok()) {
            if let Some(p) = self.pending.get_mut(&w.setting)
                && p.val == w.val
            {
                p.out = true;
            }
        }
        // A write the worker refused (meant for the other output, say) is reported as such, not dropped.
        let refused: Vec<Setting> = r
            .writes
            .iter()
            .filter(|w| w.result.is_err())
            .map(|w| w.setting)
            .collect();
        let dropped = self.drop_other_output(shown, &refused);
        // A step after a write that went out (Linux's clock source after Direct mode) failed: said as it is, whatever
        // the read-back says of the write itself.
        let follow_up = r
            .writes
            .iter()
            .find_map(|w| w.follow_up.clone().map(|t| Toast::about(w.setting, t)));
        // Linux: a clock source fix the worker made on its own after a read, and that failed (said once).
        let notice = r
            .notice
            .clone()
            .map(|t| Toast::about(Setting::DirectMode, t));
        // Playback muted for an output switch that could not be unmuted: the person must know.
        let muted = r
            .mute_notice
            .clone()
            .map(|t| Toast::about(Setting::MasterMute, t));
        if r.writes.iter().any(|w| w.recheck) {
            self.clock_check = Some(now + SETTLE_AT[0]);
        }
        let (bad, good) = self.reconcile_rest(m, r, now);
        // An Undo step of the output left would write its old value to the one in use now, also when the G6 was away
        // in between.
        if before.is_some()
            && crate::facts::output_of(&m.status) != before
            && self.undo.is_some_and(|u| {
                per_output(u.setting) && u.on != crate::facts::output_of(&m.status)
            })
        {
            self.undo = None;
        }
        // Another write's failure is said first, the clock's after it, then the mute's; none hides another.
        let bad = join_toasts(join_toasts(join_toasts(bad, follow_up), notice), muted);
        // A switch this turn failed (or the G6 contradicted) is no longer pending: what was waiting for it goes now.
        let dropped = self.drop_other_output(shown, &[]).or(dropped);
        self.follow_meant(m, meant);
        // A loaded profile is said as a whole, once its last value is answered, not value by value.
        let good = match &self.profile {
            Some(load) => {
                let ours = good
                    .as_ref()
                    .and_then(|t| t.setting)
                    .is_some_and(|s| load.all.contains(&s));
                let done = self.profile_progress(m);
                done.or(if ours { None } else { good })
            }
            None => good,
        };
        // The G6's own switch is said over "Status read from the G6.", not over an answer to a write.
        let good = match outside {
            Some(o) if good.as_ref().is_none_or(|t| t.text == STATUS_READ) => Some(Toast::about(
                Setting::Output,
                format!("The G6 switched to {}.", o.name()),
            )),
            _ => good,
        };
        // The drop is said over a confirmation (the switch's own, say), an error over both.
        bad.or(dropped).or(good)
    }

    /// The G6 is on `now`, switched outside this window (`before`: the output shown until now). A value kept per output
    /// that a slider still holds, that still waits to be sent or that a follow-up read was to settle was meant for the
    /// output left: it is dropped, neither sent nor judged by what the other output has. One meant for `now`, or for the
    /// output a switch on its way goes to, stays.
    fn leave_output(&mut self, now: Output, before: Option<Output>) {
        let coming = self
            .pending
            .get(&Setting::Output)
            .and_then(|p| output_of_val(p.val));
        let left = |s: Setting| {
            let on = self.pending.get(&s).map_or(before, |p| p.on);
            per_output(s) && on.is_some_and(|on| on != now && Some(on) != coming)
        };
        let held = self.held.map(|h| h.setting).filter(|s| left(*s));
        let flush = self.flush.map(|(s, _)| s).filter(|s| left(*s));
        // One whose write came back sent is said by `drop_other_output`.
        let mut gone: Vec<Setting> = self
            .settling
            .keys()
            .copied()
            .filter(|s| left(*s) && self.pending.get(s).is_some_and(|p| !p.out))
            .collect();
        gone.extend(held.into_iter().chain(flush));
        if held.is_some() {
            self.held = None;
        }
        if flush.is_some() {
            self.flush = None;
        }
        for s in gone {
            self.pending.remove(&s);
            self.settling.remove(&s);
        }
    }

    /// The controls stood for `before`: where they stand for another output now (a switch of ours that failed or was given
    /// up, say), what a slider of `before` still holds is let go, as [`Desk::leave_output`] does.
    fn follow_meant(&mut self, m: &Model, before: Option<Output>) {
        if let Some(now) = self.output_meant(m)
            && before.is_some_and(|b| b != now)
        {
            self.leave_output(now, before);
        }
    }

    /// The output the window's controls stand for: that of a switch on its way, or the one in use.
    pub fn output_meant(&self, m: &Model) -> Option<Output> {
        self.pending.get(&Setting::Output).map_or_else(
            || crate::facts::output_of(&m.status),
            |p| output_of_val(p.val),
        )
    }

    /// Drops, unjudged, every value kept per output that was sent on another output than the G6 shows, unless a
    /// switch to that output is still on its way. The neutral notice for the last one dropped.
    fn drop_other_output(&mut self, shown: Option<Output>, keep: &[Setting]) -> Option<Toast> {
        let shown = shown?;
        let coming = self
            .pending
            .get(&Setting::Output)
            .and_then(|p| output_of_val(p.val));
        let gone: Vec<Setting> = self
            .pending
            .iter()
            .filter(|(s, p)| {
                p.out && !keep.contains(s) && p.on.is_some_and(|o| o != shown && Some(o) != coming)
            })
            .map(|(s, _)| *s)
            .collect();
        let mut dropped = None;
        for s in gone {
            self.pending.remove(&s);
            self.settling.remove(&s);
            if self.held.is_some_and(|h| h.setting == s) {
                self.held = None;
            }
            if self.flush.is_some_and(|(fs, _)| fs == s) {
                self.flush = None;
            }
            dropped = Some(Toast::about(
                s,
                format!(
                    "{} couldn't be confirmed before the output switch.",
                    s.label()
                ),
            ));
        }
        dropped
    }

    /// The rest of [`Desk::reconcile`]: the error toast and the confirmation, apart.
    fn reconcile_rest(
        &mut self,
        m: &mut Model,
        r: ReadResult,
        now: Instant,
    ) -> (Option<Toast>, Option<Toast>) {
        let why = r.status.as_ref().err().cloned();
        let wrote = !r.writes.is_empty();
        let about = r.writes.first().map(|w| w.setting);
        m.mixer_why = r.mixer.is_none().then(|| r.mixer_why.clone()).flatten();
        let before = crate::facts::output_of(&m.status);
        m.apply(r.status, r.mixer);
        let output = crate::facts::output_of(&m.status);
        if output.is_some() && output != before {
            for (&s, p) in &mut self.pending {
                if per_output(s) && p.on == output {
                    p.before = s.confirmed(p.val, m).and_then(|_| s.current(m));
                }
            }
        }
        if let Some(why) = why {
            // A Windows mixer write doesn't go through the G6's HID interface: one that Windows took was made, read
            // or not, and is settled against the mixer read like any other.
            let (mut good, mut bad) = (None, None);
            for w in r.writes.iter().filter(|w| w.setting.is_mixer()) {
                let Some(p) = self.pending.get(&w.setting).copied() else {
                    continue;
                };
                if p.val != w.val {
                    continue;
                }
                match &w.result {
                    Err(e) => {
                        bad = Some(Toast::about(
                            w.setting,
                            format!("{} was not changed: {e}", w.setting.label()),
                        ));
                    }
                    Ok(()) => {
                        let (g, b) = (good.take(), bad.take());
                        self.answer(m, w.setting, p, now, &mut good, &mut bad);
                        // Windows took it but its mixer wasn't read back: it was made all the same.
                        if good.is_none() && bad.is_none() {
                            good = Some(Toast::about(
                                w.setting,
                                confirmation(w.setting, p.val, p.undo, true),
                            ));
                            self.remember(w.setting, p, p.val);
                        }
                        good = good.or(g);
                        bad = bad.or(b);
                    }
                }
                self.pending.remove(&w.setting);
            }
            // A HID write the G6 took was sent: only its read-back failed (the G6 can answer nothing while it settles
            // after an output switch). It stays pending and settles through the follow-up reads, or says it could
            // not be confirmed; it is never reported as not made.
            let mut sent = BTreeMap::new();
            for w in r.writes.iter().filter(|w| !w.setting.is_mixer()) {
                let Some(p) = self.pending.get(&w.setting).copied() else {
                    continue;
                };
                if p.val != w.val || w.result.is_err() {
                    continue;
                }
                if w.setting.unreadable() {
                    w.setting.put(p.val, m);
                    good = Some(Toast::about(
                        w.setting,
                        confirmation(w.setting, p.val, p.undo, true),
                    ));
                    self.remember(w.setting, p, p.val);
                    self.pending.remove(&w.setting);
                } else {
                    sent.insert(w.setting, p);
                }
            }
            // Values sent in an earlier turn and still settling were sent too, unless this turn's write of it failed.
            for s in self.settling.keys() {
                let refused = r
                    .writes
                    .iter()
                    .any(|w| w.setting == *s && w.result.is_err());
                if let Some(p) = self.pending.get(s)
                    && !refused
                {
                    sent.entry(*s).or_insert(*p);
                }
            }
            let failed = r
                .writes
                .iter()
                .find(|w| !w.setting.is_mixer() && w.result.is_err())
                .map(|w| w.setting);
            let hid_sent = failed.is_none() && r.writes.iter().any(|w| !w.setting.is_mixer());
            if hid_sent {
                // Every HID write of this turn went out. The values still waiting are another turn's (a turn is split
                // after an output switch), so they wait for that turn's answer.
                for s in sent.into_keys() {
                    self.settling.entry(s).or_insert(Settle {
                        start: now,
                        reads: 0,
                    });
                }
                return (bad, good);
            }
            let had = self
                .pending
                .keys()
                .any(|s| !s.is_mixer() && !sent.contains_key(s));
            let settling = std::mem::take(&mut self.settling);
            self.pending.clear();
            self.held = None;
            self.flush = None;
            for (s, p) in sent {
                self.pending.insert(s, p);
                let st = settling.get(&s).copied().unwrap_or(Settle {
                    start: now,
                    reads: 0,
                });
                self.settling.insert(s, st);
            }
            return if failed.is_some() || had {
                let about = failed.or(about);
                let t = Toast {
                    text: format!("The G6 is not connected, so the change was not made. {why}"),
                    setting: about,
                };
                (Some(t), None)
            } else if wrote {
                (bad, good)
            } else {
                // A read the user asked for: its answer is the reason.
                (r.user.then(|| Toast::plain(why)), None)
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
            // A newer value was asked for since this one was sent: it is still on its way. A failed output switch is
            // still said, though: the writes after it went unsent.
            if p.val != w.val {
                if w.setting == Setting::Output
                    && let Err(e) = &w.result
                {
                    bad = Some(Toast::about(
                        w.setting,
                        format!("{} was not changed: {e}", w.setting.label()),
                    ));
                }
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
            good = Some(Toast::plain(STATUS_READ));
        }
        (bad, good)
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
                    // Undo keeps what was read back (a stepped volume can read 100 for 98), so a later Ctrl+Z
                    // finds the value it left.
                    let after = s.current(m).unwrap_or(p.val);
                    self.remember(s, p, after);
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
                    format!("{} has", m.os.name)
                } else {
                    "the G6 has".to_string()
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
            if p.out {
                self.answer(m, s, p, now, good, bad);
            }
        }
    }

    /// When a follow-up read (or the give-up) is due, for the window's timer. `None` when nothing is settling, so an
    /// idle window waits for an event.
    pub fn settle_due(&self) -> Option<Instant> {
        // Only the quiet refresh waits for an effect; the settle reads after the user's own writes and their
        // give-up run on.
        let mut due: Option<Instant> = self.refresh_at.filter(|_| !self.hold);
        for at in [self.output_check, self.clock_check].into_iter().flatten() {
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
        if self.clock_check.is_some_and(|at| now >= at) {
            self.clock_check = None;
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
        let meant = self.output_meant(m);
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
        self.follow_meant(m, meant);
        let done = self.profile_progress(m);
        toast.or(done)
    }

    fn remember(&mut self, s: Setting, p: Pending, after: Val) {
        if p.displaced || p.batch {
            return;
        }
        self.undo = match p.before {
            Some(before) if s.undoable() && !p.undo && before != after => Some(Undo {
                setting: s,
                before,
                after,
                on: p.on,
            }),
            // Undoing is not undone again; a setting without Undo leaves none behind.
            _ => None,
        };
    }
}

/// Two error toasts as one: the first's text, then the second's; about the first's setting. Either alone as it is.
fn join_toasts(first: Option<Toast>, then: Option<Toast>) -> Option<Toast> {
    match (first, then) {
        (Some(a), Some(b)) => Some(Toast {
            text: format!("{} {}", a.text, b.text),
            setting: a.setting.or(b.setting),
        }),
        (a, b) => a.or(b),
    }
}

/// The settings the G6 keeps for each output on its own: the SBX switches and the EQ (`g6_proto::memory`), the SBX
/// levels (`doc/protocol.md`, "Output"), and the EQ preset and SBX profile, which are judged against the read of the
/// output in use. Smart Volume mode can write the per-output Smart Volume level as well.
pub fn per_output(s: Setting) -> bool {
    matches!(
        s,
        Setting::Sbx
            | Setting::ScoutMode
            | Setting::EffectOn(_)
            | Setting::EffectLevel(_)
            | Setting::SmartMode
            | Setting::Eq
            | Setting::EqPreset
            | Setting::EqPreamp
            | Setting::EqBand(_)
            | Setting::SbxProfile
    )
}

/// The output an output write's value names.
fn output_of_val(v: Val) -> Option<Output> {
    match v {
        Val::Int(i) => crate::facts::OUTPUTS
            .get(usize::try_from(i).ok()?)
            .and_then(|n| Output::from_name(n)),
        Val::On(_) => None,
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
#[path = "desk_tests.rs"]
mod tests;
