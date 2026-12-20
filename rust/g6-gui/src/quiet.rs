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
const CONFIRM_WAIT: Duration = Duration::from_millis(500);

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

/// How often, and how far apart, an unmute that failed is tried at once, before it is said. The window closing waits for
/// them ([`crate::worker::Worker::stop`]).
const UNMUTE_TRIES: usize = 3;
#[cfg(not(test))]
const UNMUTE_GAP: Duration = Duration::from_millis(50);
#[cfg(test)]
const UNMUTE_GAP: Duration = Duration::from_millis(1);

/// After how many tries in a row, over at least twice [`PRESENCE_EVERY`], an endpoint that isn't there while another of the
/// G6's is counts as gone for good (renamed, disabled). A G6 being plugged in brings its endpoints one after the other.
const GONE_TRIES: u8 = 3;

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
    /// Since when, and for how many tries, the endpoint has been missing while another answers.
    missing: Option<(Instant, u8)>,
    /// Nothing is owed, but the note on disk could not be taken away: the next start would undo a mute of the person's.
    stale: bool,
    /// When the unmute, or taking the note away, is tried again.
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
        let said = self.stale;
        *self = Quiet::default();
        if !dev.unmark_mute() {
            self.stale = true;
            self.retry = Some(Instant::now() + PRESENCE_EVERY);
            if !said {
                crate::log::append(
                    "the note of the output switch's mute could not be removed; trying again",
                );
            }
        }
    }

    /// Takes the note away that could not be taken before.
    pub fn tidy(&mut self, dev: &mut dyn Device) {
        if self.stale {
            self.clear(dev);
        }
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
                // One that says it failed may have been made all the same, or may still land (macOS is given 2 s for
                // it): owed, unless it reads unmuted and one unmute sent after it goes through.
                if matches!(dev.playback_mute(Some(&name)), Ok((_, false)))
                    && dev.set_playback_mute(&name, false).is_ok()
                {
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
        if old {
            let now = dev.playback_mute(Some(&name));
            if matches!(now, Ok((_, false))) {
                let told = self.told;
                self.clear(dev);
                return told.then(|| UNMUTED.to_string());
            }
            if self.is_gone(dev, &name, now.is_err()) {
                self.clear(dev);
                let text = format!(
                    "{name}, which mdmix muted for an output switch, is no longer among the G6's playback devices. If \
                     it is silent when it is back, unmute it in {}'s sound settings.",
                    g6_osaudio::OS_NAME
                );
                crate::log::append(&text);
                return Some(text);
            }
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

    /// Whether the endpoint held is gone for good: not found (`missing`) [`GONE_TRIES`] times in a row while the G6 is
    /// there with another. Without this a renamed endpoint would be owed an unmute for ever, and no switch be muted.
    fn is_gone(&mut self, dev: &mut dyn Device, held: &str, missing: bool) -> bool {
        if !missing || !matches!(dev.playback_mute(None), Ok((other, _)) if other != held) {
            self.missing = None;
            return false;
        }
        let now = Instant::now();
        let (since, tries) = self
            .missing
            .map_or((now, 1), |(since, n)| (since, n.saturating_add(1)));
        self.missing = Some((since, tries));
        tries >= GONE_TRIES && now.saturating_duration_since(since) >= PRESENCE_EVERY * 2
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

    /// The person's own playback mute (or unmute) was written, to the endpoint `at` (`None`: not known). The held
    /// endpoint's mute is theirs from now on; one written to another endpoint, or who knows where, leaves ours to be
    /// undone.
    pub fn person(&mut self, dev: &mut dyn Device, at: Option<&str>) {
        if self.hold.is_none() {
            return;
        }
        if self.hold.as_deref() == at {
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

    /// When an unmute, or taking the note away, that failed is due again.
    pub fn due(&self) -> Option<Instant> {
        self.retry.filter(|_| self.hold.is_some() || self.stale)
    }

    /// The worker ends, however it does: what is still owed is unmuted, unless the person asked for the mute. An unmute
    /// that fails leaves its file, for the next start.
    pub fn end(&mut self, dev: &mut dyn Device) {
        let Some(name) = self.hold.take() else {
            self.tidy(dev);
            return;
        };
        // Theirs only where their mute would have gone.
        if self.yielded && matches!(dev.playback_mute(None), Ok((at, _)) if at == name) {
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

/// Takes the note away: the endpoint is unmuted, or muted by the person. False when it can't. A file just written may be
/// held for a moment (a virus scanner), so it is tried a few times; one that still can't be removed is emptied, which
/// says as little ([`marked`]).
pub fn unmark(path: &Path) -> bool {
    for i in 0..4 {
        if i > 0 {
            thread::sleep(Duration::from_millis(25));
        }
        match std::fs::remove_file(path) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => {}
        }
    }
    std::fs::write(path, "").is_ok()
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
