//! Decide which device changes warrant a desktop notification. The caller supplies time and window state.

use std::time::{Duration, Instant};

use g6_proto::model::Output;

const CONNECTION_SETTLE: Duration = Duration::from_secs(2);
const OUTPUT_WRITE_SETTLE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Output(Output),
    Connection(bool),
    EffectStopped,
}

#[derive(Default)]
pub struct Observation {
    /// True for a good read, false for a missing device. An inconclusive read has no presence.
    pub present: Option<bool>,
    pub output: Option<Output>,
    pub output_pending: bool,
    pub output_sent: bool,
    pub effect_failed: bool,
}

#[derive(Default)]
pub struct Notices {
    output: Option<Output>,
    last_output_write: Option<Instant>,
    present: Option<bool>,
    /// The deadline, and whether the change began with notifications allowed.
    connection_due: Option<(Instant, bool)>,
}

impl Notices {
    pub fn observe(
        &mut self,
        now: Instant,
        allowed: bool,
        read: Observation,
    ) -> impl Iterator<Item = Notice> + use<> {
        if let Some(present) = read.present {
            match self.present {
                None => self.present = Some(present),
                Some(stable) if stable == present => self.connection_due = None,
                Some(_) => {
                    self.connection_due
                        .get_or_insert((now + CONNECTION_SETTLE, allowed));
                }
            }
            if !present {
                self.output = None;
            }
        }
        if read.output_sent {
            self.last_output_write = Some(now);
        }
        let ours = read.output_pending
            || self
                .last_output_write
                .is_some_and(|sent| now < sent + OUTPUT_WRITE_SETTLE);
        let output = read.output.and_then(|output| {
            let before = self.output.replace(output)?;
            (allowed && !ours && before != output).then_some(Notice::Output(output))
        });
        [
            output,
            (allowed && read.effect_failed).then_some(Notice::EffectStopped),
        ]
        .into_iter()
        .flatten()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.connection_due.map(|(at, _)| at)
    }

    pub fn settle(&mut self, now: Instant, allowed: bool) -> Option<Notice> {
        let (at, eligible) = self.connection_due.as_mut()?;
        *eligible &= allowed;
        if now < *at {
            return None;
        }
        let notify = *eligible;
        self.connection_due = None;
        let present = !self.present?;
        self.present = Some(present);
        notify.then_some(Notice::Connection(present))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presence(notes: &mut Notices, now: Instant, present: bool, allowed: bool) {
        assert_eq!(
            notes
                .observe(
                    now,
                    allowed,
                    Observation {
                        present: Some(present),
                        ..Default::default()
                    }
                )
                .next(),
            None
        );
    }

    #[test]
    fn initial_presence_is_quiet_and_each_stable_edge_is_reported_once() {
        for initial in [true, false] {
            let mut notes = Notices::default();
            let now = Instant::now();
            presence(&mut notes, now, initial, true);
            assert_eq!(notes.deadline(), None);
            presence(&mut notes, now, !initial, true);
            presence(&mut notes, now + Duration::from_secs(1), !initial, true);
            assert_eq!(notes.deadline(), Some(now + CONNECTION_SETTLE));
            assert_eq!(notes.settle(now, true), None);
            assert_eq!(
                notes.settle(now + CONNECTION_SETTLE, true),
                Some(Notice::Connection(!initial))
            );
            assert_eq!(notes.settle(now + CONNECTION_SETTLE, true), None);
            presence(&mut notes, now + CONNECTION_SETTLE, initial, true);
            assert_eq!(
                notes.settle(now + 2 * CONNECTION_SETTLE, true),
                Some(Notice::Connection(initial))
            );
        }
    }

    #[test]
    fn a_quick_replug_or_direct_mode_reenumeration_is_quiet() {
        let mut notes = Notices::default();
        let now = Instant::now();
        presence(&mut notes, now, true, true);
        presence(&mut notes, now, false, true);
        presence(&mut notes, now + Duration::from_secs(1), true, true);
        assert_eq!(notes.deadline(), None);
        assert_eq!(notes.settle(now + CONNECTION_SETTLE, true), None);
    }

    #[test]
    fn a_connection_change_is_not_replayed_after_enabling_or_hiding() {
        for (started, midway) in [(false, true), (true, false)] {
            let mut notes = Notices::default();
            let now = Instant::now();
            presence(&mut notes, now, true, started);
            presence(&mut notes, now, false, started);
            assert_eq!(notes.settle(now + Duration::from_secs(1), midway), None);
            assert_eq!(notes.settle(now + CONNECTION_SETTLE, true), None);
            assert_eq!(notes.deadline(), None);
        }
    }

    #[test]
    fn only_changes_between_known_outputs_outside_our_own_writes_are_reported() {
        use Output::{Headphones, Speakers};
        let mut notes = Notices::default();
        let now = Instant::now();
        let mut read = |at, output, pending, sent, allowed| {
            notes
                .observe(
                    at,
                    allowed,
                    Observation {
                        output,
                        output_pending: pending,
                        output_sent: sent,
                        ..Default::default()
                    },
                )
                .next()
        };
        assert_eq!(read(now, Some(Headphones), false, false, true), None);
        assert_eq!(read(now, Some(Speakers), true, false, true), None);
        assert_eq!(read(now, None, false, true, true), None);
        assert_eq!(read(now, Some(Headphones), false, false, true), None);
        let later = now + OUTPUT_WRITE_SETTLE;
        assert_eq!(read(later, None, false, false, true), None);
        assert_eq!(
            read(later, Some(Speakers), false, false, true),
            Some(Notice::Output(Speakers))
        );
        assert_eq!(read(later, Some(Speakers), false, false, true), None);
        assert_eq!(read(later, Some(Headphones), false, false, false), None);
        assert_eq!(read(later, Some(Headphones), false, false, true), None);
    }

    #[test]
    fn only_a_reported_effect_failure_with_notifications_allowed_is_announced() {
        let mut notes = Notices::default();
        let now = Instant::now();
        for (allowed, failed, expected) in [
            (true, false, None),
            (false, true, None),
            (true, true, Some(Notice::EffectStopped)),
            (true, false, None),
        ] {
            assert_eq!(
                notes
                    .observe(
                        now,
                        allowed,
                        Observation {
                            effect_failed: failed,
                            ..Default::default()
                        }
                    )
                    .next(),
                expected
            );
        }
    }
}
