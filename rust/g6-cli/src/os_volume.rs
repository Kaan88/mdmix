//! The volume and mute options, written through Windows as the window writes them (`g6-osaudio`), not as USB Audio
//! Control requests, which the Rust port doesn't send. Each option maps to one Windows write, and every one is
//! mapped (and so checked) before the first write of a run.
//!
//! - Playback and recording volumes are the endpoint's Windows volume in percent, as the window's sliders set it.
//! - Monitoring volumes are a topology part's level in dB: the percent goes through the G6's own monitoring curve
//!   (`g6_proto::curves`, SBC's steps of 10), and Windows clamps it to the part's range.
//! - `-channels Left` / `Right` set that channel only; `Both` (the default) sets the whole endpoint or part.

use g6_osaudio::{Flow, OS_NAME};
use g6_proto::commands;
use g6_proto::curves;
use g6_proto::model::{AudioUnit, Channels};
use g6_proto::plan::{Action, Volume};

/// One Windows write. Endpoint names are the short names Windows' G6 endpoints have; `None` is the playback master.
#[derive(Clone, Debug, PartialEq)]
pub enum OsVolume {
    EndpointVolume {
        flow: Flow,
        endpoint: Option<&'static str>,
        /// `None`: every channel; `Some(0)` left, `Some(1)` right.
        channel: Option<u32>,
        percent: i64,
    },
    EndpointMute {
        flow: Flow,
        endpoint: Option<&'static str>,
        muted: bool,
    },
    MonitoringMute {
        strip: &'static str,
        muted: bool,
    },
    MonitoringLevel {
        strip: &'static str,
        channel: Option<u32>,
        db: f64,
    },
}

/// Where a unit lives in Windows: a recording endpoint, a monitoring part, or the playback master.
enum Place {
    Playback,
    Recording(&'static str),
    Monitoring(&'static str),
}

fn place(unit: AudioUnit) -> Place {
    match unit {
        AudioUnit::Playback => Place::Playback,
        AudioUnit::RecordLineIn => Place::Recording("Line In"),
        AudioUnit::RecordMic => Place::Recording("External Mic"),
        AudioUnit::RecordSpdifIn => Place::Recording("SPDIF In"),
        AudioUnit::RecordWhatUHear => Place::Recording("What U Hear"),
        AudioUnit::MonitorLineIn => Place::Monitoring("Line In"),
        AudioUnit::MonitorMic => Place::Monitoring("External Mic"),
        AudioUnit::MonitorSpdifIn => Place::Monitoring("SPDIF In"),
    }
}

fn channel(c: Channels) -> Option<u32> {
    match c {
        Channels::Both => None,
        Channels::Left => Some(0),
        Channels::Right => Some(1),
    }
}

fn mute(unit: AudioUnit, muted: bool) -> OsVolume {
    match place(unit) {
        Place::Playback => OsVolume::EndpointMute {
            flow: Flow::Playback,
            endpoint: None,
            muted,
        },
        Place::Recording(name) => OsVolume::EndpointMute {
            flow: Flow::Recording,
            endpoint: Some(name),
            muted,
        },
        Place::Monitoring(strip) => OsVolume::MonitoringMute { strip, muted },
    }
}

fn volume(unit: AudioUnit, v: &Volume) -> Result<OsVolume, String> {
    let endpoint = |flow, endpoint| {
        if !(0..=100).contains(&v.percent) {
            return Err(format!("a volume goes from 0 to 100, not {}", v.percent));
        }
        Ok(OsVolume::EndpointVolume {
            flow,
            endpoint,
            channel: channel(v.channels),
            percent: v.percent,
        })
    };
    match place(unit) {
        Place::Playback => endpoint(Flow::Playback, None),
        Place::Recording(name) => endpoint(Flow::Recording, Some(name)),
        Place::Monitoring(strip) => {
            // the same steps and messages as the USB request had
            commands::volume(unit, v.percent, v.channels).map_err(|e| e.0)?;
            let raw = curves::raw(unit, v.percent).ok_or("no such step")?;
            Ok(OsVolume::MonitoringLevel {
                strip,
                channel: channel(v.channels),
                db: f64::from(raw as i16) / 256.0,
            })
        }
    }
}

/// The Windows write for a volume or mute action (`Action::is_usb`), `Ok(None)` for any other action, or why the
/// value can't be written.
pub fn os_volume_of(action: &Action) -> Result<Option<OsVolume>, String> {
    use Action as A;
    Ok(Some(match action {
        A::PlaybackMute(m) | A::MixerPlaybackMute(m) => mute(AudioUnit::Playback, *m),
        A::PlaybackVolume(v) => volume(AudioUnit::Playback, v)?,
        A::MixerMute(unit, m) => mute(*unit, *m),
        A::MixerVolume(unit, v) => volume(*unit, v)?,
        A::RecordingMute(m) => mute(AudioUnit::RecordMic, *m),
        A::MicRecordingVolume(v) => volume(AudioUnit::RecordMic, v)?,
        A::MicMonitoringMute(m) => mute(AudioUnit::MonitorMic, *m),
        A::MicMonitoringVolume(v) => volume(AudioUnit::MonitorMic, v)?,
        _ => return Ok(None),
    }))
}

fn side(channel: Option<u32>) -> &'static str {
    match channel {
        None => "",
        Some(0) => " (left channel)",
        Some(_) => " (right channel)",
    }
}

impl OsVolume {
    /// What the write does, for the progress lines: "the Windows volume of Speakers to 40%".
    pub fn describe(&self) -> String {
        let endpoint = |flow: &Flow, e: &Option<&str>| match (flow, e) {
            (_, Some(name)) => (*name).to_string(),
            (Flow::Playback, None) => "the G6 playback endpoint".into(),
            (Flow::Recording, None) => "the G6 recording endpoint".into(),
        };
        let on = |b: bool| if b { "on" } else { "off" };
        match self {
            OsVolume::EndpointVolume {
                flow,
                endpoint: e,
                channel,
                percent,
            } => format!(
                "the {OS_NAME} volume of {}{} to {percent}%",
                endpoint(flow, e),
                side(*channel)
            ),
            OsVolume::EndpointMute {
                flow,
                endpoint: e,
                muted,
            } => format!("the {OS_NAME} mute of {} {}", endpoint(flow, e), on(*muted)),
            OsVolume::MonitoringMute { strip, muted } => {
                format!("the {OS_NAME} monitoring mute of {strip} {}", on(*muted))
            }
            OsVolume::MonitoringLevel { strip, channel, db } => format!(
                "the {OS_NAME} monitoring level of {strip}{} to {} dB (within the range {OS_NAME} reports)",
                side(*channel),
                g6_proto::numtext::float_text(*db)
            ),
        }
    }

    /// Makes the write through `g6-osaudio`.
    pub fn apply(&self) -> Result<(), String> {
        match self {
            OsVolume::EndpointVolume {
                flow,
                endpoint,
                channel: None,
                percent,
            } => g6_osaudio::set_endpoint_volume(*flow, *endpoint, *percent),
            OsVolume::EndpointVolume {
                flow,
                endpoint,
                channel: Some(ch),
                percent,
            } => g6_osaudio::set_endpoint_channel_volume(*flow, *endpoint, *ch, *percent),
            OsVolume::EndpointMute {
                flow,
                endpoint,
                muted,
            } => g6_osaudio::set_endpoint_mute(*flow, *endpoint, *muted),
            OsVolume::MonitoringMute { strip, muted } => {
                g6_osaudio::set_monitoring_mute(strip, *muted)
            }
            OsVolume::MonitoringLevel {
                strip,
                channel: None,
                db,
            } => g6_osaudio::set_monitoring_level(strip, *db),
            OsVolume::MonitoringLevel {
                strip,
                channel: Some(ch),
                db,
            } => g6_osaudio::set_monitoring_channel_level(strip, *ch, *db),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vol(percent: i64, channels: Channels) -> Volume {
        Volume { percent, channels }
    }

    #[test]
    fn every_usb_action_has_a_windows_write() {
        let v = vol(40, Channels::Both);
        let all = [
            Action::PlaybackMute(true),
            Action::MixerPlaybackMute(false),
            Action::PlaybackVolume(v),
            Action::RecordingMute(true),
            Action::MicRecordingVolume(v),
            Action::MicMonitoringMute(true),
            Action::MicMonitoringVolume(v),
        ];
        let mut units: Vec<Action> = AudioUnit::MIXER
            .iter()
            .flat_map(|u| [Action::MixerMute(*u, true), Action::MixerVolume(*u, v)])
            .collect();
        units.extend(all);
        for a in units {
            assert!(a.is_usb());
            assert!(os_volume_of(&a).unwrap().is_some(), "{a:?}");
        }
        assert_eq!(os_volume_of(&Action::Eq(true)), Ok(None));
    }

    #[test]
    fn volumes_map_as_the_window_sets_them() {
        assert_eq!(
            os_volume_of(&Action::PlaybackVolume(vol(37, Channels::Both))),
            Ok(Some(OsVolume::EndpointVolume {
                flow: Flow::Playback,
                endpoint: None,
                channel: None,
                percent: 37,
            }))
        );
        // a recording endpoint takes any percent: Windows' scale, not the USB curve's steps of 10
        assert_eq!(
            os_volume_of(&Action::MixerVolume(
                AudioUnit::RecordWhatUHear,
                vol(33, Channels::Right)
            )),
            Ok(Some(OsVolume::EndpointVolume {
                flow: Flow::Recording,
                endpoint: Some("What U Hear"),
                channel: Some(1),
                percent: 33,
            }))
        );
        assert_eq!(
            os_volume_of(&Action::RecordingMute(true)),
            Ok(Some(OsVolume::EndpointMute {
                flow: Flow::Recording,
                endpoint: Some("External Mic"),
                muted: true,
            }))
        );
        assert_eq!(
            os_volume_of(&Action::MixerMute(AudioUnit::MonitorSpdifIn, false)),
            Ok(Some(OsVolume::MonitoringMute {
                strip: "SPDIF In",
                muted: false,
            }))
        );
        assert!(
            os_volume_of(&Action::PlaybackVolume(vol(101, Channels::Both)))
                .unwrap_err()
                .contains("0 to 100")
        );
    }

    #[test]
    fn a_monitoring_volume_is_the_g6_curve_in_db() {
        // 100 % on the mic is +9 dB, as SBC sends it; line in tops out at +0.125 dB
        let top = |unit| match os_volume_of(&Action::MixerVolume(unit, vol(100, Channels::Left))) {
            Ok(Some(OsVolume::MonitoringLevel { db, channel, .. })) => (db, channel),
            other => panic!("{other:?}"),
        };
        assert_eq!(top(AudioUnit::MonitorMic), (9.0, Some(0)));
        assert_eq!(top(AudioUnit::MonitorLineIn), (0.125, Some(0)));
        // 0 % is the bottom of the playback taper, -64 dB
        let Ok(Some(OsVolume::MonitoringLevel { db, .. })) =
            os_volume_of(&Action::MicMonitoringVolume(vol(0, Channels::Both)))
        else {
            panic!()
        };
        assert_eq!(db, -64.0);
        // off the curve's steps: refused, as before
        assert!(
            os_volume_of(&Action::MicMonitoringVolume(vol(35, Channels::Both)))
                .unwrap_err()
                .contains("steps of 10")
        );
    }

    #[test]
    fn writes_describe_themselves() {
        let w = OsVolume::EndpointVolume {
            flow: Flow::Playback,
            endpoint: None,
            channel: Some(0),
            percent: 40,
        };
        assert_eq!(
            w.describe(),
            format!("the {OS_NAME} volume of the G6 playback endpoint (left channel) to 40%")
        );
    }
}
