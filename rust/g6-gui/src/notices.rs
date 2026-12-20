//! Decide which device changes warrant a desktop notification. Time comes from the caller and the worker's checks.

use std::time::{Duration, Instant};

use g6_proto::model::Output;

use crate::worker::{PRESENCE_GAP, PRESENCE_SETTLE, Presence, PresenceSample};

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
    last_sample: Option<PresenceSample>,
}

impl Notices {
    pub fn pending(&self) -> bool {
        self.effect_due.is_some() || self.connection_due.is_some_and(|(_, eligible)| eligible)
    }

    pub fn needs_visibility(&self, read: &Observation) -> bool {
        self.pending()
            || read.outside.is_some()
            || read.effect_failed
            || self
                .stable
                .zip(read.presence)
                .is_some_and(|(stable, sample)| {
                    stable != sample.state && self.connection_due.is_none()
                })
    }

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
            .is_some_and(|(target, _)| read.output == Some(target));
        if ours || (read.output.is_some() && self.attempted.is_some_and(|(_, until)| now >= until))
        {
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
            let previous = self.last_sample.replace(sample);
            let gap = previous
                .is_some_and(|last| sample.at.saturating_duration_since(last.at) > PRESENCE_GAP);
            if gap && let Some((due, true)) = &mut self.connection_due {
                *due = sample.at + PRESENCE_SETTLE;
            }
            let returned = previous.is_some_and(|last| last.state == Presence::Absent);
            if (gap || (returned && sample.state == Presence::Listed))
                && let Some(due) = &mut self.effect_due
            {
                *due = sample.at + PRESENCE_SETTLE;
            }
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
                        if connection == Some(Notice::Connection(false)) {
                            self.effect_due = None;
                        }
                    }
                }
            }
            if sample.state == Presence::Absent {
                self.output = None;
            } else if self.effect_due.is_some_and(|at| sample.at >= at) {
                self.effect_due = None;
                effect = Some(Notice::EffectStopped);
            }
        }
        if read.effect_failed && allowed && connection != Some(Notice::Connection(false)) {
            self.effect_due
                .get_or_insert(read.presence.map_or(now, |sample| sample.at) + PRESENCE_SETTLE);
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
        assert_eq!(sample(&mut notes, resumed, Absent), None);
        assert_eq!(sample(&mut notes, resumed + PRESENCE_GAP, Absent), None);
        assert_eq!(
            sample(&mut notes, resumed + PRESENCE_SETTLE, Absent),
            Some(Notice::Connection(false))
        );
        let back = resumed + PRESENCE_SETTLE + PRESENCE_GAP;
        assert_eq!(sample(&mut notes, back, Listed), None);
        assert_eq!(sample(&mut notes, back + PRESENCE_GAP, Listed), None);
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
        assert_eq!(sample(&mut notes, now + PRESENCE_GAP, Absent), None);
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
        let late = now + OUTPUT_WRITE_SETTLE * 2;
        assert_eq!(
            notes.observe(late, true, Observation::default()).next(),
            None
        );
        assert_eq!(
            notes
                .observe(
                    late,
                    true,
                    Observation {
                        output: Some(Speakers),
                        outside: Some(Speakers),
                        ..Default::default()
                    }
                )
                .next(),
            None
        );
        assert!(notes.attempted.is_none());
        notes
            .observe(
                late,
                true,
                Observation {
                    switch_attempted: Some(Headphones),
                    ..Default::default()
                },
            )
            .count();
        assert_eq!(
            notes
                .observe(
                    late + OUTPUT_WRITE_SETTLE,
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
                    late + OUTPUT_WRITE_SETTLE,
                    true,
                    Observation {
                        output: Some(Headphones),
                        outside: Some(Headphones),
                        ..Default::default()
                    }
                )
                .next(),
            Some(Notice::Output(Headphones))
        );
    }

    #[test]
    fn an_effect_error_survives_a_quick_replug_but_a_settled_disconnect_replaces_it() {
        for quick in [false, true] {
            let mut notes = Notices::default();
            let now = Instant::now();
            assert_eq!(sample(&mut notes, now, Listed), None);
            assert_eq!(
                notes
                    .observe(
                        now,
                        true,
                        Observation {
                            presence: Some(PresenceSample {
                                state: Absent,
                                at: now
                            }),
                            effect_failed: true,
                            ..Default::default()
                        }
                    )
                    .next(),
                None
            );
            let back = now + PRESENCE_GAP;
            if quick {
                assert_eq!(sample(&mut notes, back, Listed), None);
                assert_eq!(sample(&mut notes, now + PRESENCE_SETTLE, Listed), None);
                assert_eq!(
                    sample(&mut notes, back + PRESENCE_SETTLE, Listed),
                    Some(Notice::EffectStopped)
                );
            } else {
                assert_eq!(sample(&mut notes, back, Absent), None);
                assert_eq!(
                    sample(&mut notes, now + PRESENCE_SETTLE, Absent),
                    Some(Notice::Connection(false))
                );
                assert_eq!(sample(&mut notes, back + PRESENCE_SETTLE, Listed), None);
                assert_eq!(
                    sample(&mut notes, back + PRESENCE_SETTLE + PRESENCE_GAP, Listed),
                    None
                );
                assert_eq!(
                    sample(&mut notes, back + PRESENCE_SETTLE * 2, Listed),
                    Some(Notice::Connection(true))
                );
            }
        }
    }

    #[test]
    fn an_effect_deadline_uses_the_worker_sample_even_if_delivery_was_delayed() {
        let mut notes = Notices::default();
        let at = Instant::now();
        let late = at + Duration::from_secs(3);
        for n in 0..=2 {
            let got = notes
                .observe(
                    late,
                    true,
                    Observation {
                        presence: Some(PresenceSample {
                            state: Listed,
                            at: at + PRESENCE_GAP * n,
                        }),
                        effect_failed: n == 0,
                        ..Default::default()
                    },
                )
                .next();
            assert_eq!(got, (n == 2).then_some(Notice::EffectStopped));
        }
    }

    #[test]
    fn a_pending_output_write_suppresses_an_external_read() {
        use Output::{Headphones, Speakers};
        let mut notes = Notices::default();
        let now = Instant::now();
        for (output, pending, expected) in [
            (Speakers, false, None),
            (Headphones, true, None),
            (Speakers, false, Some(Notice::Output(Speakers))),
        ] {
            assert_eq!(
                notes
                    .observe(
                        now,
                        true,
                        Observation {
                            output: Some(output),
                            outside: Some(output),
                            output_pending: pending,
                            ..Default::default()
                        }
                    )
                    .next(),
                expected
            );
        }
    }
}
