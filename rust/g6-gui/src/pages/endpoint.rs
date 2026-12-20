//! An endpoint's Windows settings behind its gear, as SoundBlaster Command has them: Audio Quality, the left/right
//! balance and the two defaults. Used by the Playback page (the playback endpoint) and the Recording page (each input).

use super::prelude::*;

/// SBC's "Audio Quality": Windows' default format of the endpoint, as a dropdown of the formats it takes. Windows
/// only (`None` elsewhere): it is the endpoint's format, and SBC sends the G6 nothing for it (`g6-sbc-mit-d`).
fn quality_row(m: &Model, s: Setting, label: &str, endpoint: &str) -> Option<Item> {
    if !m.os.endpoint_settings {
        return None;
    }
    let found = s.formats(m.mixer.as_ref());
    // A format in use that is no PCM choice is described as Windows has it.
    let text = s
        .current(m)
        .map(|v| s.text(v))
        .or_else(|| found.and_then(|(fc, _)| fc.current_text.clone()))
        .unwrap_or_else(|| DASH.to_string());
    let options: Vec<String> = s.options_in(m).into_iter().map(|(l, _)| l).collect();
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    let bind = match quality_bind(found.map(|(fc, _)| fc), s) {
        Ok(s) => live(s),
        Err(why) => Bind::Off(why),
    };
    Some(
        row(label, dd(text, &options, bind))
            .help(&format!(
                "{} default format for {endpoint} (shared mode).",
                m.os.owns()
            ))
            .child()
            .item(),
    )
}

/// What an "Audio Quality" dropdown can do: choose among the probed list, or say why it can't (the endpoint missing,
/// the probe still to come, refused, or empty).
pub(crate) fn quality_bind(
    fc: Option<&g6_osaudio::FormatChoices>,
    s: Setting,
) -> Result<Setting, Why> {
    use g6_osaudio::{Probe, ProbeError};
    let fc = fc.ok_or(Why::NoEndpoint)?;
    match fc.probe {
        Probe::Refused(ProbeError::ExclusiveNotAllowed) => Err(Why::ExclusiveNotAllowed),
        Probe::Refused(ProbeError::DeviceInUse) => Err(Why::DeviceInUse),
        Probe::NotYet => Err(Why::FormatsPending),
        Probe::Done if fc.supported.is_empty() => Err(Why::NoFormats),
        Probe::Done => Ok(s),
    }
}

/// Whether Windows gave anything of endpoint `i` (`model::OS_ENDPOINTS`) that its gear would show: an endpoint it
/// doesn't expose has no gear rather than a panel of dashes.
pub(crate) fn has_endpoint_settings(m: &Model, i: u8) -> bool {
    let Some(mx) = m.mixer.as_ref().filter(|_| m.os.endpoint_settings) else {
        return false;
    };
    let k = usize::from(i);
    mx.balance[k].is_some()
        || mx.defaults[k].is_some()
        || quality_setting(i).is_some_and(|s| s.formats(Some(mx)).is_some())
}

/// The "Audio Quality" of endpoint `i`, where SBC has one.
pub(crate) fn quality_setting(i: u8) -> Option<Setting> {
    match i {
        0 => Some(Setting::PlaybackQuality),
        n if crate::model::QUALITY_INPUTS.contains(&(n - 1)) => {
            Some(Setting::RecordingQuality(n - 1))
        }
        _ => None,
    }
}

/// A row with the gear of endpoint `i` when Windows exposes it, followed (while the gear is open) by its settings.
pub(crate) fn with_gear(m: &Model, r: kit::RowSpec, i: u8, open: Option<u8>) -> Vec<Item> {
    if !has_endpoint_settings(m, i) {
        return vec![r.item()];
    }
    let is_open = open == Some(i);
    let mut out = vec![r.gear(i, is_open).item()];
    if is_open {
        out.extend(endpoint_settings(m, i));
    }
    out
}

/// SBC's settings of an endpoint, behind its gear: Audio Quality, the left/right balance, and the "Set Default"
/// pair (default device, default communication device), each a switch that is on where the endpoint has that role.
pub(crate) fn endpoint_settings(m: &Model, i: u8) -> Vec<Item> {
    let mx = m.mixer.as_ref();
    let k = usize::from(i);
    let endpoint = crate::model::os_endpoint(i).2;
    let bal = mx.and_then(|x| x.balance[k]);
    let defaults = mx.and_then(|x| x.defaults[k]);
    let gate = |present: bool, s: Setting| {
        if !m.os.endpoint_settings {
            Bind::Off(Why::NotWindows)
        } else if present {
            live(s)
        } else {
            Bind::Off(Why::NoEndpoint)
        }
    };
    let role = |on: Option<bool>, s: Setting| match on {
        Some(true) => Bind::Off(Why::AlreadyDefault),
        _ => gate(on.is_some(), s),
    };
    let mut out: Vec<Item> = quality_setting(i)
        .and_then(|s| quality_row(m, s, "Audio Quality", endpoint))
        .into_iter()
        .collect();
    if bal.is_some() {
        out.push(
            row(
                "Balance",
                Ctl::Slider {
                    frac: bal.map(|b| ((b + 100) as f32 / 200.0).clamp(0.0, 1.0)),
                    reading: bal.map_or(DASH.into(), facts::balance_text),
                    from_middle: true,
                    bind: gate(bal.is_some(), Setting::Balance(i)),
                },
            )
            .help(&format!(
                "{} left/right balance of {endpoint}.",
                m.os.owns()
            ))
            .child()
            .item(),
        );
    }
    if defaults.is_some() {
        out.push(
            toggle_row(
                "Set as Default Device",
                defaults.map(|d| d.0),
                role(defaults.map(|d| d.0), Setting::DefaultDevice(i)),
            )
            .help(&format!(
                "Set {endpoint} as the {} default device.",
                m.os.owns()
            ))
            .child()
            .item(),
        );
    }
    // A system without a communication role shows no switch for it.
    if defaults.is_some() && m.os.communication_role {
        out.push(
            toggle_row(
                "Set as Default Communication Device",
                defaults.map(|d| d.1),
                role(defaults.map(|d| d.1), Setting::DefaultComm(i)),
            )
            .help(&format!(
                "Set {endpoint} as the Windows default communication device."
            ))
            .child()
            .item(),
        );
    }
    out
}
