//! The cards of each page, from the device state (with the values still on their way drawn over it). A control the
//! CLI can write is bound to its setting; the rest are inert with the reason (`kit::Why`).
//!
//! A value the G6 did not give shows as "—", a choice with no answer has nothing chosen, and a slider with no
//! value has its track alone.
//!
//! One file per page, in the sidebar's order: [`playback`] (with [`speakers`], its speaker test), [`sbx`],
//! [`equalizer`], [`recording`], [`mixer`], [`lighting`] and [`profiles`]; [`endpoint`] is the gear panel that
//! Playback and Recording share. The Signal chain isn't made of cards: see `crate::chain`.

mod endpoint;
mod equalizer;
mod lighting;
mod mixer;
mod playback;
mod profiles;
mod recording;
mod sbx;
mod speakers;

#[cfg(test)]
pub use equalizer::{eq_plot, handle_column};
pub use equalizer::{handle_track, handle_y};
pub(crate) use lighting::lighting_bind;
pub(crate) use profiles::profile_words;
pub(crate) use sbx::EFFECTS;

/// What every page's file starts from.
mod prelude {
    pub(crate) use std::time::Instant;

    pub(crate) use g6_proto::effects::Effect;
    pub(crate) use g6_proto::model::SbxControl;
    pub(crate) use g6_proto::params::{EQ_BAND_LABELS, EQ_GAIN_MAX_DB, EQ_GAIN_MIN_DB};
    pub(crate) use g6_proto::status::DeviceStatus;
    pub(crate) use mdshared_ui::controls::button::Kind;
    pub(crate) use mdshared_ui::gfx::{Face, Painter, Rect, Rgb, mix};
    pub(crate) use mdshared_ui::meter::{LevelMeter, draw_meter};

    pub(crate) use super::endpoint::*;
    pub(crate) use super::mixer::{db_slider, strip_slider};
    pub(crate) use super::speakers::speakers_card;
    pub(crate) use super::{
        DIRECT_HELP, frac, live, mixer_mute_bind, mixer_volume_bind, toggle_row,
    };
    pub(crate) use crate::dial;
    pub(crate) use crate::facts::{self, DASH};
    pub(crate) use crate::intent::{self, SWATCHES, Setting, Val};
    pub(crate) use crate::kit::widgets;
    pub(crate) use crate::kit::{
        self, Bind, Card, Ctl, Draw, Env, Hit, Item, Job, Part, Saved, SliderKind, Tone, Why, dd,
        dimmed, row, seg, value,
    };
    pub(crate) use crate::levels::{Meters, NO_METER};
    pub(crate) use crate::model::{Conn, MONITORING, MixerView, Model, Page, RECORDING, Strip};
}

use prelude::*;

pub(crate) fn frac(level: Option<i64>, max: f32) -> Option<f32> {
    level.map(|v| (v as f32 / max).clamp(0.0, 1.0))
}

pub(crate) fn live(s: Setting) -> Bind {
    Bind::Live(s)
}

/// A Windows strip control that is live only when Windows gave the value it would write.
pub(crate) fn mixer_volume_bind(present: Option<u8>, s: Setting) -> Bind {
    if present.is_some() {
        Bind::Live(s)
    } else {
        Bind::Off(Why::NoEndpoint)
    }
}

pub(crate) fn mixer_mute_bind(present: Option<bool>, s: Setting) -> Bind {
    if present.is_some() {
        Bind::Live(s)
    } else {
        Bind::Off(Why::NoEndpoint)
    }
}

/// What Direct mode does, on its page and on the Signal chain's button.
pub(crate) const DIRECT_HELP: &str = "The shortest path to the DAC. Bypasses SBX, Scout Mode and EQ, and turns off \
     SPDIF-Out Direct. The G6 doesn't record while it is on, and reconnects on USB when it changes.";

/// The banner over the SBX and Equalizer pages while Direct mode is on.
pub(crate) const DIRECT_BYPASS: &str = "Direct mode is on: SBX, Scout Mode and EQ are bypassed.";

/// The banner over the Recording page while Direct mode is on (the owner's G6: the mic and What U Hear go silent).
pub(crate) const DIRECT_RECORDING: &str =
    "Recording doesn't work in Direct Mode. Turn Direct Mode off to use the G6's inputs.";

pub(crate) fn toggle_row(label: &str, on: Option<bool>, bind: Bind) -> kit::RowSpec {
    row(label, Ctl::Toggle(on, bind))
}

/// A banner above a page: why part of it is out of use.
pub struct Notice {
    pub warn: bool,
    pub text: String,
}

pub fn notices(page: Page, m: &Model) -> Vec<Notice> {
    let mut out = Vec::new();
    if matches!(page, Page::Sbx | Page::Equalizer) && m.direct() {
        out.push(Notice {
            warn: true,
            text: DIRECT_BYPASS.into(),
        });
    } else if page == Page::Microphone && m.direct() {
        out.push(Notice {
            warn: true,
            text: DIRECT_RECORDING.into(),
        });
    } else if page == Page::Sbx && m.status.sbx_enabled == Some(false) {
        out.push(Notice {
            warn: false,
            text: if m.status.scout_mode == Some(true) {
                "Scout Mode is on, so SBX is off and the effects below are not applied.".into()
            } else {
                "SBX is off: the effects below are not applied.".into()
            },
        });
    }
    out
}

/// The badges at the right of a page's title.
pub fn tags(page: Page, m: &Model) -> Vec<(String, Tone)> {
    let mut out = Vec::new();
    // The values are the last ones read, not this run's: say so quietly, with no banner over the page.
    if m.conn == Conn::Cached {
        out.push(("Reading…".into(), Tone::Quiet));
    }
    let s = &m.status;
    match page {
        Page::Sbx => {
            if s.direct_mode == Some(true) {
                out.push(("DIRECT".into(), Tone::Lit));
            }
            if s.sbx_enabled == Some(true) {
                out.push(("SBX".into(), Tone::Lit));
            }
            if s.scout_mode == Some(true) {
                out.push(("SCOUT".into(), Tone::Lit));
            }
        }
        Page::Equalizer if s.eq_enabled == Some(true) => out.push(("ON".into(), Tone::Lit)),
        Page::Playback | Page::Microphone if s.direct_mode == Some(true) => {
            out.push(("DIRECT".into(), Tone::Lit))
        }
        _ => {}
    }
    out
}

/// The cards of a page. The signal chain isn't made of cards: see `chain::draw_chain`. `meters` is the live playback
/// level (Windows only); without a source the Mixer's strips say so rather than show a level.
pub fn cards(
    page: Page,
    m: &Model,
    meters: &Meters,
    now: Instant,
    gear: Option<u8>,
) -> Vec<Card<'static>> {
    match page {
        Page::Sbx => sbx::sbx(m),
        Page::Equalizer => equalizer::equalizer(m),
        Page::Playback => playback::playback(m, gear),
        Page::Mixer => mixer::mixer(m, meters, now),
        Page::Microphone => recording::microphone(m, gear),
        Page::Lighting => lighting::lighting(m),
        Page::Profiles => profiles::profiles(m),
        Page::Chain => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
