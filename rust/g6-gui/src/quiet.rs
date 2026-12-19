//! Playback muted while the window switches the output, so a jump between the two outputs' volumes isn't heard (#30).
//!
//! The mute is the computer's own of the G6's playback endpoint, the one the window's Mute button sets
//! (`g6_osaudio`). The worker mutes right before the switch goes out, waits until the G6 reports the new output, and
//! unmutes. It is held for as short as that: the full read-back comes after it.
//!
//! A G6 left muted is the worst that can happen here, so the unmute is owed from before the mute is written and is
//! made on every way out: a switch that failed or was never confirmed, the window closing, a panic ([`Quiet::end`]).
//! One that fails is tried again and then said, and the worker keeps trying (a G6 unplugged half way is unmuted when it
//! is back). Playback that was muted before, or whose mute can't be read, is left alone.

use std::thread;
use std::time::{Duration, Instant};

use g6_proto::model::Output;

use crate::worker::{Device, PRESENCE_EVERY, pause};

/// How long the G6 is waited for to report the new output, before playback is unmuted all the same. One query that is
/// never answered takes 500 ms of it.
#[cfg(not(test))]
const CONFIRM_WAIT: Duration = Duration::from_millis(1500);
#[cfg(test)]
const CONFIRM_WAIT: Duration = Duration::from_millis(30);

/// Between two of those queries.
#[cfg(not(test))]
const CONFIRM_GAP: Duration = Duration::from_millis(50);
#[cfg(test)]
const CONFIRM_GAP: Duration = Duration::from_millis(1);

/// How long playback stays muted once the G6 reports the new output. The G6 answers within a millisecond of taking the
/// switch, and it goes on sending the new output's values after that, so its answer alone does not say that its
/// analogue side has settled. Not measured on the hardware: if the jump is still heard, this is the figure to raise.
#[cfg(not(test))]
const UNMUTE_SETTLE: Duration = Duration::from_millis(150);
#[cfg(test)]
const UNMUTE_SETTLE: Duration = Duration::from_millis(2);

/// How often, and how far apart, an unmute that failed is tried at once, before it is said. Short: the window closing
/// waits a second in all ([`crate::worker::Worker::stop`]).
const UNMUTE_TRIES: usize = 3;
#[cfg(not(test))]
const UNMUTE_GAP: Duration = Duration::from_millis(50);
#[cfg(test)]
const UNMUTE_GAP: Duration = Duration::from_millis(1);

/// What is said once an unmute that had failed is made after all.
pub const UNMUTED: &str = "Playback is unmuted again.";

/// The mute held for an output switch.
#[derive(Debug, Default)]
pub struct Quiet {
    /// The playback endpoint muted, which is owed an unmute.
    hold: Option<String>,
    /// The person asked for a mute while the switch was under way: theirs stands, unless it can't be written.
    yielded: bool,
    /// The unmute failed and that was said.
    told: bool,
    /// When it is tried again.
    retry: Option<Instant>,
}

impl Quiet {
    /// Before the switch goes out: mutes playback if it isn't muted. A mute that fails doesn't stop the switch.
    pub fn begin(&mut self, dev: &mut dyn Device) {
        // Still muted from a switch before this one: its unmute is owed already.
        if self.hold.is_some() || !dev.mutes_switches() || dev.leaving() {
            return;
        }
        let name = match dev.playback_mute(None) {
            Ok((name, false)) => name,
            Ok((_, true)) => return,
            Err(e) => {
                crate::log::append(&format!(
                    "playback was not muted for the output switch: its mute could not be read: {e}"
                ));
                return;
            }
        };
        // Owed before it is written: a mute that says it failed may have been made all the same.
        *self = Quiet {
            hold: Some(name.clone()),
            ..Quiet::default()
        };
        if let Err(e) = dev.set_playback_mute(&name, true) {
            crate::log::append(&format!(
                "playback was not muted for the output switch: {e}"
            ));
        }
    }

    /// After the switch went out: waits until the G6 reports `to`, a short while at most.
    pub fn wait_for(&self, dev: &mut dyn Device, to: Output) {
        if self.hold.is_none() {
            return;
        }
        let until = Instant::now() + CONFIRM_WAIT;
        while !dev.leaving() {
            if dev.output_now() == Some(to) {
                pause(dev, UNMUTE_SETTLE);
                return;
            }
            if Instant::now() >= until {
                return;
            }
            pause(dev, CONFIRM_GAP);
        }
    }

    /// Unmutes what `begin` muted. `asked` is the playback mute the person has asked for and that is still to be
    /// written, if any: a mute is left to them. Gives what to say: the unmute failed (once), or it was made after
    /// having failed.
    pub fn release(&mut self, dev: &mut dyn Device, asked: Option<bool>) -> Option<String> {
        let name = self.hold.clone()?;
        match asked {
            Some(true) => self.yielded = true,
            Some(false) => self.yielded = false,
            None => {}
        }
        if self.yielded {
            return None;
        }
        let tries = if self.told { 1 } else { UNMUTE_TRIES };
        match unmute(dev, &name, tries) {
            Ok(()) => {
                let told = self.told;
                *self = Quiet::default();
                told.then(|| UNMUTED.to_string())
            }
            Err(why) => {
                self.retry = Some(Instant::now() + PRESENCE_EVERY);
                if std::mem::replace(&mut self.told, true) {
                    return None;
                }
                let text = format!(
                    "Playback is still muted: mdmix muted it for the output switch and could not unmute it ({}). \
                     It keeps trying.",
                    why.trim_end_matches('.')
                );
                crate::log::append(&text);
                Some(text)
            }
        }
    }

    /// The person's own playback mute (or unmute) was written: the mute is theirs now, whatever it is. One that failed
    /// leaves ours, which is then undone; not one refused because the window is closing.
    pub fn person(&mut self, written: bool, leaving: bool) {
        if written {
            *self = Quiet::default();
        } else if !leaving {
            self.yielded = false;
        }
    }

    /// When an unmute that failed is due again.
    pub fn due(&self) -> Option<Instant> {
        self.retry.filter(|_| self.hold.is_some())
    }

    /// The worker ends, however it does: what is still owed is unmuted, unless the person asked for the mute.
    pub fn end(&mut self, dev: &mut dyn Device) {
        if let Some(name) = self.hold.take().filter(|_| !self.yielded)
            && let Err(why) = unmute(dev, &name, UNMUTE_TRIES)
        {
            crate::log::report(&format!(
                "playback is still muted: it was muted for an output switch and could not be unmuted: {why}"
            ));
        }
    }
}

/// Unmutes `name`. An unmute that says it failed was made when the endpoint reads unmuted.
fn unmute(dev: &mut dyn Device, name: &str, tries: usize) -> Result<(), String> {
    let mut why = String::new();
    for i in 0..tries {
        if i > 0 {
            thread::sleep(UNMUTE_GAP);
        }
        match dev.set_playback_mute(name, false) {
            Ok(()) => return Ok(()),
            Err(e) => why = e,
        }
    }
    match dev.playback_mute(Some(name)) {
        Ok((_, false)) => Ok(()),
        _ => Err(why),
    }
}

#[cfg(test)]
#[path = "quiet_tests.rs"]
mod tests;
