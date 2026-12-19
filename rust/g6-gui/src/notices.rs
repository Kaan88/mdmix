//! Decide which device changes warrant a desktop notification. Time comes from the caller and the worker's checks.

use std::time::{Duration, Instant};

use g6_proto::model::Output;

use crate::worker::{PRESENCE_SETTLE, Presence, PresenceSample};

const OUTPUT_WRITE_SETTLE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Output(Output),
    Connection(bool),
    EffectStopped,
}

#[derive(Default)]
pub struct Observation {
    pub presence: Option<PresenceSample>,
    pub output: Option<Output>,
    pub outside: Option<Output>,
    pub output_pending: bool,
    pub switch_attempted: Option<Output>,
    pub effect_failed: bool,
}

#[derive(Default)]
pub struct Notices {
    attempted: Option<(Output, Instant)>,
    output: Option<Output>,
    stable: Option<Presence>,
    connection_due: Option<(Instant, bool)>,
    effect_due: Option<Instant>,
}

impl Notices {
    /// Going foreground or switching notifications off invalidates work that was waiting to be sent.
    pub fn silence(&mut self) {
        if let Some((_, eligible)) = &mut self.connection_due {
            *eligible = false;
        }
        self.effect_due = None;
    }

    pub fn observe(
        &mut self,
        now: Instant,
        allowed: bool,
        read: Observation,
    ) -> impl Iterator<Item = Notice> + use<> {
        if !allowed {
            self.silence();
        }
        if let Some(target) = read.switch_attempted {
            self.attempted = Some((target, now + OUTPUT_WRITE_SETTLE));
        }
        let ours = self
            .attempted
            .is_some_and(|(target, until)| now < until && read.output == Some(target));
        if ours || self.attempted.is_some_and(|(_, until)| now >= until) {
            self.attempted = None;
        }
        let changed = read.output.is_some_and(|output| {
            self.output
                .replace(output)
                .is_some_and(|before| before != output)
        });
        let reconnecting = self.stable == Some(Presence::Absent) || self.connection_due.is_some();
        let output = read
            .outside
            .filter(|_| allowed && changed && !ours && !read.output_pending && !reconnecting)
            .map(Notice::Output);

        let mut connection = None;
        let mut effect = None;
        if let Some(sample) = read.presence {
            match self.stable {
                None if sample.state == Presence::Listed => self.stable = Some(Presence::Listed),
                None => {}
                Some(stable) if stable == sample.state => self.connection_due = None,
                Some(_) => {
                    let (at, eligible) = *self
                        .connection_due
                        .get_or_insert((sample.at + PRESENCE_SETTLE, allowed));
                    if sample.at >= at {
                        self.stable = Some(sample.state);
                        self.connection_due = None;
                        connection = eligible
                            .then_some(Notice::Connection(sample.state == Presence::Listed));
                    }
                }
            }
            if sample.state == Presence::Absent {
                self.output = None;
                self.effect_due = None;
            } else if self.effect_due.is_some_and(|at| sample.at >= at) {
                self.effect_due = None;
                effect = Some(Notice::EffectStopped);
            }
        }
        if read.effect_failed
            && allowed
            && !read.presence.is_some_and(|s| s.state == Presence::Absent)
        {
            self.effect_due.get_or_insert(now + PRESENCE_SETTLE);
        }
        [output, effect, connection].into_iter().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Presence::{Absent, Listed};

    fn sample(notes: &mut Notices, at: Instant, state: Presence) -> Option<Notice> {
        notes
            .observe(
                at,
                true,
                Observation {
                    presence: Some(PresenceSample { state, at }),
                    ..Default::default()
                },
            )
            .next()
    }

    #[test]
    fn startup_and_short_replugs_are_quiet_and_stable_edges_need_a_fresh_listing() {
        let mut notes = Notices::default();
        let now = Instant::now();
        assert_eq!(sample(&mut notes, now, Absent), None);
        let booted = now + PRESENCE_SETTLE;
        assert_eq!(sample(&mut notes, booted, Listed), None);
        let lost = booted + PRESENCE_SETTLE;
        assert_eq!(sample(&mut notes, lost, Absent), None);
        assert_eq!(sample(&mut notes, lost + PRESENCE_SETTLE / 2, Listed), None);
        let lost = lost + PRESENCE_SETTLE;
        assert_eq!(sample(&mut notes, lost, Absent), None);
        let resumed = lost + PRESENCE_SETTLE * 10;
        assert_eq!(
            notes
                .observe(
                    resumed,
                    true,
                    Observation {
                        presence: Some(PresenceSample {
                            state: Absent,
                            at: lost + PRESENCE_SETTLE / 2
                        }),
                        ..Default::default()
                    }
                )
                .next(),
            None,
            "a listing queued before sleep is still too early"
        );
        assert_eq!(
            sample(&mut notes, resumed, Absent),
            Some(Notice::Connection(false))
        );
        let back = resumed + PRESENCE_SETTLE;
        assert_eq!(sample(&mut notes, back, Listed), None);
        assert_eq!(
            sample(&mut notes, back + PRESENCE_SETTLE, Listed),
            Some(Notice::Connection(true))
        );
    }

    #[test]
    fn a_connection_change_is_not_replayed_after_showing_the_window() {
        let mut notes = Notices::default();
        let now = Instant::now();
        assert_eq!(sample(&mut notes, now, Listed), None);
        assert_eq!(sample(&mut notes, now, Absent), None);
        notes.silence();
        assert_eq!(sample(&mut notes, now + PRESENCE_SETTLE, Absent), None);
    }

    #[test]
    fn a_late_own_target_is_swallowed_once_and_the_next_switch_is_external() {
        use Output::{Headphones, Speakers};
        let mut notes = Notices::default();
        let now = Instant::now();
        assert_eq!(
            notes
                .observe(
                    now,
                    true,
                    Observation {
                        output: Some(Speakers),
                        ..Default::default()
                    }
                )
                .next(),
            None
        );
        assert_eq!(
            notes
                .observe(
                    now,
                    true,
                    Observation {
                        switch_attempted: Some(Headphones),
                        ..Default::default()
                    }
                )
                .next(),
            None
        );
        let mut outside = |at, output| {
            notes
                .observe(
                    at,
                    true,
                    Observation {
                        output: Some(output),
                        outside: Some(output),
                        ..Default::default()
                    },
                )
                .next()
        };
        assert_eq!(outside(now + Duration::from_secs(3), Headphones), None);
        assert_eq!(
            outside(now + Duration::from_secs(4), Speakers),
            Some(Notice::Output(Speakers))
        );
        assert_eq!(
            outside(now + Duration::from_secs(5), Headphones),
            Some(Notice::Output(Headphones))
        );
        assert_eq!(
            notes
                .observe(
                    now,
                    true,
                    Observation {
                        switch_attempted: Some(Speakers),
                        ..Default::default()
                    }
                )
                .next(),
            None
        );
        assert_eq!(
            notes
                .observe(
                    now + OUTPUT_WRITE_SETTLE,
                    true,
                    Observation {
                        output: Some(Speakers),
                        outside: Some(Speakers),
                        ..Default::default()
                    }
                )
                .next(),
            Some(Notice::Output(Speakers))
        );
    }

    #[test]
    fn an_effect_error_is_delayed_and_an_unplug_cancels_it() {
        for unplug in [false, true] {
            let mut notes = Notices::default();
            let now = Instant::now();
            assert_eq!(sample(&mut notes, now, Listed), None);
            assert_eq!(
                notes
                    .observe(
                        now,
                        true,
                        Observation {
                            effect_failed: true,
                            ..Default::default()
                        }
                    )
                    .next(),
                None
            );
            if unplug {
                assert_eq!(sample(&mut notes, now + PRESENCE_SETTLE / 4, Absent), None);
            }
            assert_eq!(sample(&mut notes, now + PRESENCE_SETTLE / 2, Listed), None);
            assert_eq!(
                sample(&mut notes, now + PRESENCE_SETTLE, Listed),
                (!unplug).then_some(Notice::EffectStopped)
            );
        }
    }
}
