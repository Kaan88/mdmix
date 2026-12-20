//! The window's side of the device: asking for a read, taking its result, running a one-off job (a test sound, the
//! saved lighting), and passing a control's intent to the desk and the worker.

use super::*;
use crate::kit::Saved;

impl App {
    /// Asks the worker for a status read. `user` says a person asked, so the result is announced.
    pub(super) fn ask_read(&mut self, user: bool) {
        if self.device_paused() {
            if user {
                self.say_update_paused();
            }
            return;
        }
        if !self.model.have_status || matches!(self.model.conn, Conn::Away(_)) {
            self.model.conn = Conn::Reading;
        }
        if !self.worker.ask(Cmd::Read { user }) {
            self.model.conn = Conn::Away("The device worker is not running.".into());
        }
        self.sync_dialog();
    }

    /// Saves the status on screen as what the next start opens on (in tests, keeps it in `cached_out`).
    pub(super) fn store_cache(&mut self) {
        let c = Cached {
            status: self.model.status.clone(),
            mixer: self.model.mixer.clone(),
        };
        // No file in tests: `Prefs::path`, which the cache's path follows, is None there.
        cache::save(&c);
        #[cfg(test)]
        {
            self.cached_out = Some(c);
        }
    }

    /// Playback still muted for an output switch is said where it is seen: with the window out of sight the words wait
    /// until it is back ([`App::say_kept`]), and go when the unmute was made meanwhile.
    fn keep_for_later(&mut self, r: &mut ReadResult) {
        if (self.out_of_sight() || self.device_paused())
            && let Some(text) = r.mute_notice.take()
        {
            self.kept = Some(text).filter(|t| t != crate::quiet::UNMUTED);
        }
    }

    /// What waited for the window to be seen again.
    pub(super) fn say_kept(&mut self) {
        if !self.out_of_sight()
            && !self.device_paused()
            && let Some(text) = self.kept.take()
        {
            self.say(Toast::about(Setting::MasterMute, text));
        }
    }

    /// The controls stood for `before`: where they stand for another output now, [`App::output_left`].
    pub(super) fn follow_output(&mut self, before: Option<g6_proto::model::Output>) {
        let after = self.desk.output_meant(&self.model);
        if before.is_some() && after.is_some() && before != after {
            self.output_left();
        }
    }

    /// The controls stand for another output now: a slider of the one left is out of the hand, and an open list of that
    /// output's choices closes. The desk has ended the gesture on such a slider and dropped what it still had to send,
    /// so a key held on one moves nothing until it is pressed again ([`App::slider_key`]); the focus stays on it.
    fn output_left(&mut self) {
        #[cfg(windows)]
        self.access_output_left();
        let of_output = crate::desk::per_output;
        if matches!(self.pressed, Some(Hit::Set(s, _)) if of_output(s)) {
            self.pressed = None;
        }
        if self.capture.as_ref().is_some_and(|c| of_output(c.setting)) {
            self.capture = None;
        }
        let list = self.fx.menu.as_ref().is_some_and(|m| {
            m.items
                .iter()
                .any(|i| matches!(i.id, Hit::Set(s, _) if of_output(s)))
        });
        if list {
            self.fx.menu = None;
            self.menu_down = false;
        }
    }

    pub(super) fn read_done(&mut self, r: ReadResult) {
        self.read_done_at(r, Instant::now());
    }

    pub(super) fn read_done_at(&mut self, mut r: ReadResult, now: Instant) {
        // The writes of the turn are settled against its read; a read the user asked for says how it went.
        let read_ok = r.status.is_ok();
        let ended = r.effect_ended.clone();
        let may_end = r.may_end_effect();
        use crate::worker::PresenceReading;
        let presence = match r.presence {
            Some(PresenceReading::Check(sample)) => {
                self.observe_notices(
                    now,
                    crate::notices::Observation {
                        presence: Some(sample),
                        ..Default::default()
                    },
                );
                return;
            }
            Some(PresenceReading::WithStatus(sample)) => Some(sample),
            None => None,
        };
        let mut observed = crate::notices::Observation {
            presence,
            output: r.accepted_output,
            outside: r.outside.filter(|_| r.outside_mdmix),
            output_pending: self.desk.pending.contains_key(&Setting::Output),
            switch_attempted: r.switch_attempted,
            ..Default::default()
        };
        self.keep_for_later(&mut r);
        let before = self.desk.output_meant(&self.model);
        if let Some(t) = self.desk.reconcile(&mut self.model, r, Instant::now()) {
            self.say(t);
        }
        self.follow_output(before);
        if self.device_paused() {
            self.observe_notices(now, observed);
            self.sync_dialog();
            self.redraw();
            return;
        }
        // An effect the worker stopped by itself (a frame failed: the G6 went away), or one whose G6 is now away,
        // is gone from the window too. The worker is told to stop whenever the window drops the effect: a read can
        // fail while the frames still go (a status query timed out), and an effect chosen while the worker was
        // reading after a failed frame would start there after this result. Then the window and the worker agree.
        let had = self.model.effect.is_some();
        if let Some(t) = effect_after_read(&mut self.model, ended, may_end) {
            self.say(t);
        }
        observed.effect_failed = had && self.model.effect.is_none();
        if observed.effect_failed {
            self.send(Cmd::StopEffect { restore: false });
        }
        self.observe_notices(now, observed);
        // A full status read is what the next start opens on.
        if read_ok && self.model.conn == Conn::Connected {
            self.store_cache();
            // The app found the G6: the effect that ran when it was last open starts again, once, unless the light
            // is off now (a G6 that powers up dark). Then nothing starts but the effect stays in the prefs: only a
            // static colour or Off the user chooses clears it. After the cache is saved: the light the effect turns
            // on is not a reading.
            if let Some(saved) = self.resume.take()
                && self.model.status.rgb_enabled != Some(false)
            {
                for cmd in intent::resume_cmds(&mut self.model, saved) {
                    self.send(cmd);
                }
            }
        }
        if matches!(self.model.conn, Conn::Away(_)) {
            self.capture = None;
            if matches!(self.pressed, Some(Hit::Set(..))) {
                self.pressed = None;
            }
            // A control that went away can't finish its gesture, including a picker without Apply or Cancel.
            self.fx.pick = None;
            if let Some(setting) = self.desk.dragging() {
                self.desk.abandon(setting, now);
            }
            // Its choices can't be written any more.
            self.fx.menu = None;
            self.menu_down = false;
        }
        self.page_changed();
        self.sync_meter();
        self.sync_dialog();
        self.redraw();
    }

    /// A user action on a device control: the desk decides what goes to the worker, except the lighting effects,
    /// which this window streams itself.
    /// A [`Hit::Run`]: a test sound on its own thread (its end comes back as [`UserEvent::Job`]), or a change to
    /// the saved lighting, written at once.
    pub(super) fn run_job(&mut self, job: Job) {
        if self.device_paused() && !matches!(job, Job::Update(_)) {
            self.say_update_paused();
            return;
        }
        use g6_device::lighting_store::LightingProfile;
        match job {
            Job::SpeakerTest(_) | Job::VoiceTest => {
                if self.sounding {
                    // A speaker test press while the speaker test plays stops it.
                    if self.speaker_testing && matches!(job, Job::SpeakerTest(_)) {
                        self.sound_stop
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                        self.say(Toast::plain("Stopping the speaker test…"));
                    } else {
                        self.say(Toast::plain("A test sound is still playing."));
                    }
                    return;
                }
                let Some(proxy) = self.jobs.clone() else {
                    return;
                };
                self.sounding = true;
                self.speaker_testing = matches!(job, Job::SpeakerTest(_));
                self.sound_stop = Default::default();
                let stop = std::sync::Arc::clone(&self.sound_stop);
                let task = move || -> String {
                    let mut steps = Vec::new();
                    let r = match job {
                        Job::SpeakerTest(k) => {
                            let channel = g6_osaudio::signal::SPEAKER_BITS
                                .get(usize::from(k))
                                .map(|(_, short, _)| *short);
                            g6_osaudio::settings::speaker_test_until(
                                channel,
                                &mut |s| steps.push(s.to_string()),
                                &|| stop.load(std::sync::atomic::Ordering::SeqCst),
                            )
                        }
                        _ => g6_osaudio::settings::voice_test(3.0, &mut |s| {
                            steps.push(s.to_string())
                        }),
                    };
                    match r {
                        Ok(()) if matches!(job, Job::VoiceTest) => {
                            "Voice test done: that was your microphone as others hear it.".into()
                        }
                        Ok(()) => "Speaker test done.".into(),
                        Err(e) => e,
                    }
                };
                let spawned = std::thread::Builder::new()
                    .name("g6-test-sound".into())
                    .spawn(move || {
                        // A panic in the test still ends it: the window must not wait for it forever.
                        let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task))
                            .unwrap_or_else(|_| "The test sound stopped with an error.".into());
                        let _ = proxy.send_event(UserEvent::Job(text));
                    });
                if spawned.is_err() {
                    self.sounding = false;
                    self.speaker_testing = false;
                    self.say(Toast::plain("The test sound could not start."));
                } else if matches!(job, Job::VoiceTest) {
                    self.say(Toast::plain(
                        "Recording 3 s from the External Mic, then playing it back…",
                    ));
                } else {
                    self.say(Toast::plain(
                        "Playing the speaker test… (press a speaker test again to stop it)",
                    ));
                }
            }
            Job::SaveSwatch | Job::RemoveSwatch => {
                if let Err(t) = self.reload_lighting() {
                    self.say(Toast::plain(t));
                    return;
                }
                // The colour the page shows, a write still waiting for its read-back included.
                let Some(c) = self.desk.shown(&self.model).colour else {
                    self.say(Toast::plain("Pick a colour first."));
                    return;
                };
                let before = self.model.saved.clone();
                if job == Job::SaveSwatch {
                    self.model.saved.add_swatch(c);
                } else {
                    self.model.saved.remove_swatch(c);
                }
                self.commit_lighting(before);
            }
            Job::SaveLighting => {
                if let Err(t) = self.reload_lighting() {
                    self.say(Toast::plain(t));
                    return;
                }
                // The lighting as the page shows it, a write still waiting for its read-back included.
                let m = self.desk.shown(&self.model);
                let n = (1..)
                    .map(|i| format!("Profile {i}"))
                    .find(|name| self.model.saved.profile(name).is_none())
                    .unwrap_or_default();
                let p = LightingProfile {
                    name: n.clone(),
                    on: m.status.rgb_enabled,
                    rgb: m.colour,
                    effect: m.effect.map(|e| e.name().to_string()),
                    period: m.effect.map(|e| m.period_of(e)),
                    ring: m.status.ring_enabled,
                };
                let before = self.model.saved.clone();
                match self.model.saved.save_profile(p) {
                    Ok(()) => {
                        if self.commit_lighting(before) {
                            self.say(Toast::plain(format!("Saved the lighting as {n}.")));
                        }
                    }
                    Err(e) => {
                        self.model.saved = before;
                        self.say(Toast::plain(e));
                    }
                }
            }
            Job::DeleteLighting(saved) => {
                // By the name shown: the file may have changed under the window since.
                let shown = self.saved_profile(saved).map(|p| p.name.clone());
                if let Err(t) = self.reload_lighting() {
                    self.say(Toast::plain(t));
                    return;
                }
                if let Some(name) = shown {
                    let before = self.model.saved.clone();
                    if !self.model.saved.delete_profile(&name) {
                        // Gone from the file meanwhile (deleted elsewhere): nothing to delete or write.
                        self.say(Toast::plain(format!("{name} is no longer saved.")));
                    } else if self.commit_lighting(before) {
                        self.say(Toast::plain(format!("Deleted {name}.")));
                    }
                }
            }
            Job::Profile(f) => self.profile_file(f),
            Job::Update(action) => self.update_action(action),
            Job::ApplyLighting(saved) => {
                let Some(p) = self.saved_profile(saved).cloned() else {
                    return;
                };
                if self.refuse_away(None) {
                    return;
                }
                for (s, v) in intent::lighting_profile_intents(&p, self.model.os.meter) {
                    if s == Setting::Effect {
                        // At the period the profile saved, not the effect's default.
                        let colour = self.desk.shown(&self.model).colour;
                        for cmd in intent::effect_cmds_at(&mut self.model, colour, v, p.period) {
                            self.send(cmd);
                        }
                        self.remember_effect(s, v);
                        self.sync_meter();
                        self.redraw();
                    } else {
                        self.intent(s, v, Phase::Click);
                    }
                }
            }
        }
    }

    /// The saved lighting profile a button names.
    fn saved_profile(&self, saved: Saved) -> Option<&g6_device::lighting_store::LightingProfile> {
        let mut all = self.model.saved.profiles.iter();
        all.find(|p| Saved::of(&p.name) == saved)
    }

    /// With no G6 to write to, says so (about `s`) as the desk does for its own writes. A lighting effect doesn't go
    /// through the desk, and a key can come between the read that found the G6 gone and the frame that shows it.
    fn refuse_away(&mut self, s: Option<Setting>) -> bool {
        if self.model.conn == Conn::Connected && self.model.have_status {
            return false;
        }
        let text = "The G6 is not connected, so nothing was changed.";
        self.say(s.map_or_else(|| Toast::plain(text), |s| Toast::about(s, text)));
        true
    }

    /// Reads the saved lighting again before a change, so one made meanwhile (by the `g6` command, or another
    /// window) is kept rather than overwritten. An error leaves the model's store as it was and says why: the caller
    /// must then not change it, as saving that stale store would lose what the file holds.
    pub(super) fn reload_lighting(&mut self) -> Result<(), String> {
        #[cfg(test)]
        if let Some(e) = tests::STORE_FAIL.with(|f| f.borrow().load.clone()) {
            return Err(format!("The saved lighting could not be read: {e}"));
        }
        #[cfg(test)]
        if let Some(file) = tests::STORE_FAIL.with(|f| f.borrow().file.clone()) {
            self.model.saved = file;
        }
        #[cfg(not(test))]
        if let Some(path) = g6_device::lighting_store::lighting_store_path() {
            self.model.saved = g6_device::lighting_store::LightingStore::load(&path)
                .map_err(|e| format!("The saved lighting could not be read: {e}"))?;
        }
        Ok(())
    }

    /// Saves a change made to the store; if the write fails, says why and puts the store back as `before` (what the
    /// file still holds), so the window doesn't show a change that isn't saved. True when it was written.
    fn commit_lighting(&mut self, before: g6_device::lighting_store::LightingStore) -> bool {
        match self.save_lighting() {
            Ok(()) => true,
            Err(t) => {
                self.model.saved = before;
                self.say(Toast::plain(t));
                false
            }
        }
    }

    /// Writes the saved lighting to the per-user data folder; an error says why.
    pub(super) fn save_lighting(&mut self) -> Result<(), String> {
        #[cfg(test)]
        if let Some(e) = tests::STORE_FAIL.with(|f| f.borrow().save.clone()) {
            return Err(format!("The saved lighting could not be written: {e}"));
        }
        #[cfg(not(test))]
        if let Some(path) = g6_device::lighting_store::lighting_store_path() {
            self.model
                .saved
                .save(&path)
                .map_err(|e| format!("The saved lighting could not be written: {e}"))?;
        }
        Ok(())
    }

    pub(super) fn intent(&mut self, s: Setting, v: Val, phase: Phase) {
        self.intent_sent(s, v, phase);
    }

    /// [`App::intent`], true when the desk's write of `v` went to the worker now (not throttled, not refused). The
    /// colour picker goes through here, so a picked colour stops a running effect and ends the remembered one as the
    /// Colour row's would.
    pub(super) fn intent_sent(&mut self, s: Setting, v: Val, phase: Phase) -> bool {
        if self.device_paused() {
            self.say_update_paused();
            return false;
        }
        // An effect is not one write: the worker streams its frames, and choosing one starts or stops that stream.
        if matches!(
            s,
            Setting::Effect | Setting::EffectPeriod | Setting::MusicWheel
        ) {
            self.send_effect(s, v);
            return false;
        }
        let mut wrote = false;
        let now = self.now();
        let meant = self.desk.output_meant(&self.model);
        // A slider value kept per output that still waits goes before the switch, on the output it was set on.
        if s == Setting::Output
            && let Some(cmd) = self.desk.before_switch(&self.model, now)
        {
            self.send(cmd);
            wrote = true;
        }
        match self.desk.intent(&self.model, s, v, phase, now) {
            Ok(cmd) => {
                // A static colour, or the light going off, stops a running effect before the desk writes. A click on
                // the colour already set writes nothing, so the effect puts that colour back itself: stopped without
                // it, the light would stay on whatever frame went last. A colour that doesn't go now (held back by
                // the throttle, or a drag or release that didn't move) leaves the effect running: the stop goes with
                // the write when the tick sends it ([`App::send_ticked`]), so the light never sits on a frame.
                let colour_held = s == Setting::Colour && cmd.is_none() && phase != Phase::Click;
                let mut stops = Vec::new();
                if !colour_held {
                    stops = self.effect_cmds(s, v);
                    self.remember_effect(s, v);
                }
                if cmd.is_none() && phase == Phase::Click && s == Setting::Colour {
                    for c in &mut stops {
                        if let Cmd::StopEffect { restore } = c {
                            *restore = true;
                            self.model.status.rgb_enabled = Some(true);
                        }
                    }
                }
                for c in stops {
                    self.send(c);
                }
                if let Some(cmd) = cmd {
                    self.send(cmd);
                    wrote = true;
                }
                self.sync_meter();
            }
            Err(t) => self.say(t),
        }
        // A switch chosen in the tray while a slider is held.
        self.follow_output(meant);
        self.redraw();
        wrote
    }

    /// The effect commands a change of `s` to `v` asks for, a new run taking the colour the window shows (a pick
    /// still pending included).
    pub(super) fn effect_cmds(&mut self, s: Setting, v: Val) -> Vec<Cmd> {
        let colour = self.desk.shown(&self.model).colour;
        intent::effect_cmds_in(&mut self.model, colour, s, v)
    }

    /// The effect commands (if any) a change of `s` to `v` asks for, sent in order; a page on which the meter can
    /// run is re-evaluated, since Music needs it wherever the window is.
    pub(super) fn send_effect(&mut self, s: Setting, v: Val) {
        if self.refuse_away(Some(s)) {
            return;
        }
        for cmd in self.effect_cmds(s, v) {
            self.send(cmd);
        }
        self.remember_effect(s, v);
        self.sync_meter();
        self.redraw();
    }

    /// Keeps the prefs' effect as the user's last choice left it ([`intent::effect_pref_after`]); a change is saved at
    /// once, as a crash must not forget it. Called after the model took the change.
    pub(super) fn remember_effect(&mut self, s: Setting, v: Val) {
        if matches!(
            s,
            Setting::Effect | Setting::EffectPeriod | Setting::Colour | Setting::Lighting
        ) {
            self.resume = None;
        }
        let colour = self.desk.shown(&self.model).colour;
        let now = intent::effect_pref_after(self.prefs.effect, &self.model, colour, s, v);
        if now != self.prefs.effect {
            self.prefs.effect = now;
            self.prefs.save();
        }
    }

    pub(super) fn send(&mut self, cmd: Cmd) {
        if self.device_paused() {
            return;
        }
        if !self.worker.ask(cmd) {
            self.model.conn = Conn::Away("The device worker is not running.".into());
            self.desk.pending.clear();
            // No worker streams an effect any more, and Music must not keep the meter polling for it.
            self.model.effect = None;
            self.sync_meter();
        }
    }

    /// Ctrl+Z: the last single setting back to what it was, as a new write. Undoing back to a static colour stops a
    /// running effect first, as picking that colour would.
    pub(super) fn undo(&mut self) {
        if self.device_paused() {
            return;
        }
        match self.desk.undo(&self.model, Instant::now()) {
            Ok(Some(cmd)) => {
                if let Cmd::Write(w) = &cmd {
                    self.send_effect(w.setting, w.val);
                }
                self.send(cmd);
            }
            Ok(None) => {}
            Err(t) => self.say(t),
        }
        self.redraw();
    }
}
