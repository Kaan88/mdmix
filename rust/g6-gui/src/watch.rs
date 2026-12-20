//! Noticing an output switched outside this window: the G6 follows its headphone jack by itself, and SBC, the `g6`
//! command line or another program can switch it too (`doc/protocol.md`, "Output").
//!
//! The worker asks the G6 for its output alone, one query, about every [`WATCH_EVERY`] while it has nothing else to do
//! and between a lighting effect's frames. An answer that differs from the last read is asked for once more after
//! [`WATCH_CONFIRM`]; when it stands, the worker reads the whole status. Nothing is written to the G6. No answer is
//! no news: it neither changes the output nor calls the G6 away (the presence check does that).

use std::time::{Duration, Instant};

use g6_proto::model::Output;

use crate::quiet::Quiet;
use crate::worker::{Device, PRESENCE_EVERY};

/// How often the output is asked for.
#[cfg(not(test))]
pub const WATCH_EVERY: Duration = Duration::from_secs(1);
#[cfg(test)]
pub const WATCH_EVERY: Duration = Duration::from_millis(10);

/// How long after a differing answer the output is asked for again, before it is believed: right after a write the G6
/// can answer wrongly for a moment, and after switching itself it sends the new output's values for a while. The
/// figure is not measured on the hardware.
#[cfg(not(test))]
pub(crate) const WATCH_CONFIRM: Duration = Duration::from_millis(300);
#[cfg(test)]
pub(crate) const WATCH_CONFIRM: Duration = Duration::from_millis(3);

/// How long after a write a read can still show a wrong output, in a turn of its own too. Not measured on the hardware.
#[cfg(not(test))]
const AFTER_WRITE: Duration = Duration::from_millis(500);
#[cfg(test)]
const AFTER_WRITE: Duration = Duration::from_millis(5);

/// At most this many reads of the whole status in [`READS_SPAN`] on the watch's account, so answers that never agree
/// (or a jack with a loose contact) don't keep the G6 busy.
const READS_MAX: usize = 20;
const READS_SPAN: Duration = Duration::from_secs(60);

/// What the worker knows about the G6, carried from turn to turn.
#[derive(Debug, Default)]
pub struct Known {
    /// The output the last read showed. A write meant for the other output is refused unsent.
    pub seen: Option<Output>,
    /// The output the G6 was last known to be on: by a read with no write before it in its turn (right after a write the
    /// G6 can answer wrongly), or by a switch of ours that was confirmed.
    settled: Option<Output>,
    /// The per-output memory knows `settled`. Not after a switch that was never confirmed: its memory was kept without a
    /// last target, so that the output it left isn't taken as stale when the switch shows late.
    told: bool,
    /// Whether the G6 was there at the last read or check; `None` before the first.
    pub there: Option<bool>,
    /// When something was last sent to the G6.
    sent_at: Option<Instant>,
    /// Time shared by the write and read paths in a worker test.
    #[cfg(test)]
    pub(crate) test_time: Option<Instant>,
    /// The output the G6 named twice, a moment apart, when it was asked right before a write of this turn.
    pub confirmed: Option<Output>,
    /// Playback muted for an output switch, and the unmute owed for it.
    pub quiet: Quiet,
}

impl Known {
    pub fn settled_output(&self) -> Option<Output> {
        self.settled
    }
    /// Our own switch to `to` was seen made. Give the output to the next turn even without a full read.
    pub fn switched(&mut self, to: Output) {
        self.seen = Some(to);
        self.settled = Some(to);
        self.told = true;
    }

    /// Our own switch went out (or may have), but the G6 wasn't seen to make it.
    pub fn switch_unsure(&mut self) {
        self.told = false;
    }

    /// Something was sent to the G6.
    pub fn sent(&mut self, at: Instant) {
        self.sent_at = Some(at);
    }

    pub fn clock(&self) -> Instant {
        #[cfg(test)]
        if let Some(at) = self.test_time {
            return at;
        }
        Instant::now()
    }

    /// A read showed the G6 on `now`; `wrote`: the turn sent it something before. Another output than before is not
    /// believed then, nor within [`AFTER_WRITE`] of a write unless the G6 was just asked for it
    /// ([`Known::confirmed`]): the watch asks again. Gives the output when the G6 was
    /// switched to it outside this window, and tells the per-output memory. Only the memory's file is written, never
    /// the G6.
    pub fn note(
        &mut self,
        dev: &mut dyn Device,
        now: Output,
        wrote: bool,
    ) -> Option<(Output, bool)> {
        let moved = self.settled != Some(now);
        let lately = self.confirmed != Some(now)
            && self
                .sent_at
                .is_some_and(|at| self.clock().saturating_duration_since(at) < AFTER_WRITE);
        if moved && (wrote || lately) {
            return None;
        }
        // After an unconfirmed switch the output left keeps its fresh entry, until it is written to again.
        let mut external = false;
        if moved || (wrote && !self.told) {
            external = dev.found_on(now);
            self.told = true;
        }
        let outside = moved && self.settled.is_some();
        self.settled = Some(now);
        outside.then_some((now, external))
    }

    /// Whether `now`, the G6's answer, is what the window was last told.
    fn agrees(&self, now: Output) -> bool {
        self.seen == Some(now) && self.settled == Some(now)
    }
}

/// When to ask for the output next, and what came of it.
#[derive(Debug)]
pub struct Watch {
    /// When the next query is due.
    pub next: Instant,
    /// A differing answer, to be heard once more before it is believed.
    heard: Option<Output>,
    /// When the watch's latest reads were made.
    reads: Vec<Instant>,
}

impl Watch {
    pub fn new(now: Instant) -> Watch {
        Watch {
            next: now + WATCH_EVERY,
            heard: None,
            reads: Vec::new(),
        }
    }

    /// The status was just read: the next query is an interval away, and an answer from before it counts for nothing.
    pub fn rest(&mut self, now: Instant) {
        self.heard = None;
        self.next = now + WATCH_EVERY;
    }

    /// Asks for the output. True when it has changed since the last read, so the whole status is to be read.
    pub fn changed(&mut self, dev: &mut dyn Device, known: &Known) -> bool {
        let answer = dev.output_now();
        self.heard_at(answer, known, Instant::now())
    }

    fn heard_at(&mut self, answer: Option<Output>, known: &Known, now: Instant) -> bool {
        let before = self.heard.take();
        let Some(o) = answer else {
            // A silent G6 costs up to the query's whole wait, so it is asked less often.
            self.next = now + PRESENCE_EVERY;
            return false;
        };
        self.next = now + WATCH_EVERY;
        if known.agrees(o) {
            return false;
        }
        if before != Some(o) {
            self.heard = Some(o);
            self.next = now + WATCH_CONFIRM;
            return false;
        }
        self.reads
            .retain(|at| now.saturating_duration_since(*at) < READS_SPAN);
        if self.reads.len() >= READS_MAX {
            return false;
        }
        self.reads.push(now);
        true
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
