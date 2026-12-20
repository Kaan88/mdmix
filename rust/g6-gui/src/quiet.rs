//! Playback muted while the window switches the output, so a jump between the two outputs' volumes isn't heard (#30).
//!
//! The mute is the computer's own of the G6's playback endpoint, the one the window's Mute button sets
//! (`g6_osaudio`). The worker mutes right before the switch goes out, waits until the G6 reports the new output, and
//! unmutes. It is held for as short as that: the full read-back comes after it.
//!
//! A G6 left muted is the worst that can happen here, so the unmute is owed from before the mute is written and is
//! made on every way out: a switch that failed or was never confirmed, the window closing, a panic ([`Quiet::end`]).
//! One that fails is tried again and then said, and the worker keeps trying (a G6 unplugged half way is unmuted when it
//! is back). The debt is on disk too ([`mark`]), from before the mute until the unmute was made: a program killed in
//! between, a logoff or a power cut leaves the file, and the next start unmutes ([`Quiet::load`]) whenever the G6 is
//! there. Where the file can't be written, nothing is muted. Playback that was muted before, or whose mute can't be
//! read, is left alone.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use g6_proto::model::Output;

use crate::prefs::Prefs;
use crate::worker::{Device, PRESENCE_EVERY, pause};

/// How long after the mute the switch goes out: what the system has already handed the G6 to play is played by then.
/// Not measured on the hardware.
#[cfg(not(test))]
const MUTE_LEAD: Duration = Duration::from_millis(30);
#[cfg(test)]
const MUTE_LEAD: Duration = Duration::from_millis(2);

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
    /// The debt is an earlier run's, from the file.
    inherited: bool,
    /// When it is tried again.
    retry: Option<Instant>,
}

impl Quiet {
    /// At the start: the unmute an earlier run still owed, whether switches are muted now or not.
    pub fn load(dev: &mut dyn Device) -> Quiet {
        let hold = dev.marked_mute();
        Quiet {
            inherited: hold.is_some(),
            retry: hold.is_some().then(Instant::now),
            hold,
            ..Quiet::default()
        }
    }

    /// Nothing is owed any more.
    fn clear(&mut self, dev: &mut dyn Device) {
        *self = Quiet::default();
        dev.unmark_mute();
    }

    /// Before the switch goes out: mutes playback if it isn't muted. A mute that fails doesn't stop the switch.
    pub fn begin(&mut self, dev: &mut dyn Device) {
        // Still muted from a switch before this one: its unmute is owed already.
        if self.hold.is_some() || !dev.mutes_switches() {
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
        if let Err(e) = dev.mark_mute(&name) {
            crate::log::append(&format!(
                "playback was not muted for the output switch: it could not be noted on disk: {e}"
            ));
            return;
        }
        // Owed before it is written, whatever comes of writing it.
        *self = Quiet {
            hold: Some(name.clone()),
            ..Quiet::default()
        };
        match dev.set_playback_mute(&name, true) {
            Ok(()) => pause(dev, MUTE_LEAD),
            Err(e) => {
                crate::log::append(&format!(
                    "playback was not muted for the output switch: {e}"
                ));
                // One that says it failed may have been made all the same: owed unless it reads unmuted.
                if matches!(dev.playback_mute(Some(&name)), Ok((_, false))) {
                    self.clear(dev);
                }
            }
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
        self.last_asked(asked);
        if self.yielded {
            return None;
        }
        // An old debt: the endpoint may have been unmuted since, by the person or by coming back.
        let old = self.told || self.inherited;
        if old && matches!(dev.playback_mute(Some(&name)), Ok((_, false))) {
            let told = self.told;
            self.clear(dev);
            return told.then(|| UNMUTED.to_string());
        }
        match unmute(dev, &name, if old { 1 } else { UNMUTE_TRIES }) {
            Ok(()) => {
                self.clear(dev);
                old.then(|| UNMUTED.to_string())
            }
            Err(why) => {
                self.retry = Some(Instant::now() + PRESENCE_EVERY);
                // An earlier run's endpoint that isn't there is no news: the G6 isn't plugged in yet.
                if self.inherited && dev.playback_mute(Some(&name)).is_err() {
                    return None;
                }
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

    /// The playback mute the person asked for last and that isn't written: a mute is left to them, an unmute is ours to
    /// make. `None` asks for nothing new.
    pub fn last_asked(&mut self, asked: Option<bool>) {
        self.yielded = asked.unwrap_or(self.yielded);
    }

    /// Whether an unmute is owed.
    pub fn holds(&self) -> bool {
        self.hold.is_some()
    }

    /// The person's own playback mute (`muted`) was written, to the endpoint `at` (`None`: not known). The held
    /// endpoint's mute is theirs from now on; one written to another endpoint leaves ours to be undone.
    pub fn person(&mut self, dev: &mut dyn Device, muted: bool, at: Option<&str>) {
        let Some(held) = self.hold.as_deref() else {
            return;
        };
        if at.map_or(muted, |at| at == held) {
            self.clear(dev);
        } else {
            self.yielded = false;
        }
    }

    /// The endpoint muted on our account while the person's own mute waits to be written: the window must not show it
    /// as muted yet.
    pub fn disguised(&self) -> Option<&str> {
        self.hold.as_deref().filter(|_| self.yielded)
    }

    /// When an unmute that failed is due again.
    pub fn due(&self) -> Option<Instant> {
        self.retry.filter(|_| self.hold.is_some())
    }

    /// The worker ends, however it does: what is still owed is unmuted, unless the person asked for the mute. An unmute
    /// that fails leaves its file, for the next start.
    pub fn end(&mut self, dev: &mut dyn Device) {
        let Some(name) = self.hold.take() else {
            return;
        };
        if self.yielded {
            self.clear(dev);
            return;
        }
        match unmute(dev, &name, UNMUTE_TRIES) {
            Ok(()) => self.clear(dev),
            Err(why) => crate::log::report(&format!(
                "playback is still muted: it was muted for an output switch and could not be unmuted ({}); the next \
                 start tries again",
                why.trim_end_matches('.')
            )),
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

// ---- the debt on disk ----

/// The file that says playback is muted for an output switch, next to the settings.
const FILE: &str = "muted-for-switch.txt";
/// What its one line starts with; the endpoint's name follows.
const HEAD: &str = "muted ";

/// Where it is; `None` where there is no settings folder (and in tests, so none touches the real one).
pub fn marker_path() -> Option<PathBuf> {
    Prefs::path().map(|p| p.with_file_name(FILE))
}

/// Notes that `endpoint` is about to be muted.
pub fn mark(path: &Path, endpoint: &str) -> Result<(), String> {
    g6_device::write_atomic(path, &format!("{HEAD}{endpoint}\n"))
}

/// Takes the note away: the endpoint is unmuted, or muted by the person.
pub fn unmark(path: &Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        crate::log::report(&format!("{} not removed: {e}", path.display()));
    }
}

/// The endpoint an earlier run left muted. A file that doesn't say is removed.
pub fn marked(path: &Path) -> Option<String> {
    let text = match std::fs::read(path) {
        Ok(t) => String::from_utf8(t).unwrap_or_default(),
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                crate::log::report(&format!("{} not read: {e}", path.display()));
            }
            return None;
        }
    };
    let name = text
        .strip_prefix(HEAD)
        .and_then(|t| t.strip_suffix('\n'))
        .filter(|n| !n.trim().is_empty() && !n.contains(char::is_control));
    if name.is_none() {
        crate::log::report(&format!("{} names no endpoint; removed", path.display()));
        unmark(path);
    }
    name.map(str::to_string)
}

#[cfg(test)]
#[path = "quiet_tests.rs"]
mod tests;
