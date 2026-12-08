//! The G6's playback clock on Linux, which has to follow Direct mode.
//!
//! The G6's ALSA card has an enumerated control `Speaker Clock Source` with the items 'DSP Clock' and 'Stereo
//! Direct'. Turning Direct mode on over HID leaves it on 'DSP Clock', and then ALSA refuses 352.8 kHz and higher
//! sample rates. So whenever `g6` or the window turns Direct mode on, the control is set to 'Stereo Direct', and
//! when Direct mode goes off, back to 'DSP Clock'. The write is `amixer -c <card> cset
//! iface=MIXER,name='Speaker Clock Source' '<item>'`, by control name and item name, never by index, and it is read
//! back. Windows and macOS have no such control: there everything here is `None` / a no-op.

/// The G6's ALSA control that picks the playback clock.
pub const CONTROL: &str = "Speaker Clock Source";
/// Its item while Direct mode is off.
pub const DSP: &str = "DSP Clock";
/// Its item while Direct mode is on: on 'DSP Clock' ALSA refuses 352.8 kHz and above.
pub const DIRECT: &str = "Stereo Direct";

/// The clock source item that goes with Direct mode `direct`.
pub fn item_for(direct: bool) -> &'static str {
    if direct { DIRECT } else { DSP }
}

/// The G6's clock source as ALSA has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockSource {
    /// The G6's ALSA card number.
    pub card: u32,
    /// The current item ('DSP Clock', 'Stereo Direct').
    pub item: String,
}

impl ClockSource {
    /// Whether the clock source goes with Direct mode `direct`; `None` when Direct mode is unknown.
    pub fn matches(&self, direct: Option<bool>) -> Option<bool> {
        direct.map(|d| self.item == item_for(d))
    }
}

/// The `id` argument amixer takes for the control: by interface and name.
pub(crate) fn id() -> String {
    format!("iface=MIXER,name={CONTROL}")
}

/// The command that sets the clock source to `item`, as a shell takes it (the dry run prints it; the backend runs
/// the same arguments).
pub fn command(card: u32, item: &str) -> String {
    format!("amixer -c {card} cset iface=MIXER,name='{CONTROL}' '{item}'")
}

/// The error for a Direct mode change that went out to the G6 while the clock source did not follow: `why` is
/// what went wrong.
pub fn failure(direct: bool, why: &str) -> String {
    format!(
        "Direct mode was turned {} on the G6, but the clock source was not set to '{}' ({why}). {}",
        if direct { "on" } else { "off" },
        item_for(direct),
        if direct {
            "Until it is, ALSA refuses 352.8 kHz and higher rates."
        } else {
            "Set it by hand or turn Direct mode on and off again."
        }
    )
}

/// The clock source of the G6: `None` where there is no such control to follow (Windows, macOS), otherwise the item
/// or why it could not be read.
pub fn read() -> Option<Result<ClockSource, String>> {
    #[cfg(target_os = "linux")]
    {
        Some(read_with(&mut crate::alsa_sys::System))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Sets the clock source to the item for Direct mode `direct` and reads it back: `Ok(Some(card))` when it was
/// written, `Ok(None)` when it was right already or this system has no such control, `Err` with why otherwise
/// (pass it to [`failure`]).
pub fn follow(direct: bool) -> Result<Option<u32>, String> {
    #[cfg(target_os = "linux")]
    {
        follow_with(&mut crate::alsa_sys::System, direct)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = direct;
        Ok(None)
    }
}

#[cfg(any(target_os = "linux", test))]
use crate::alsa::{Alsa, Control, g6_controls, parse_contents};

#[cfg(any(target_os = "linux", test))]
fn clock_of(card: u32, controls: &[Control]) -> Result<(ClockSource, &Control), String> {
    let ctl = controls
        .iter()
        .find(|c| c.name == CONTROL)
        .ok_or_else(|| format!("the G6's ALSA card {card} has no '{CONTROL}' control"))?;
    let item = ctl
        .item()
        .ok_or_else(|| format!("'{CONTROL}' on ALSA card {card} reads no item"))?;
    Ok((
        ClockSource {
            card,
            item: item.into(),
        },
        ctl,
    ))
}

/// [`read`] on `alsa`.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn read_with(alsa: &mut dyn Alsa) -> Result<ClockSource, String> {
    let (card, controls) = g6_controls(alsa)?;
    clock_of(card, &controls).map(|(c, _)| c)
}

/// [`follow`] on `alsa`.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn follow_with(alsa: &mut dyn Alsa, direct: bool) -> Result<Option<u32>, String> {
    let item = item_for(direct);
    let (card, controls) = g6_controls(alsa)?;
    let (now, ctl) = clock_of(card, &controls)?;
    if now.item == item {
        return Ok(None);
    }
    if !ctl.items.iter().any(|i| i == item) {
        return Err(format!(
            "'{CONTROL}' on ALSA card {card} has no item '{item}', only {}",
            ctl.items
                .iter()
                .map(|i| format!("'{i}'"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let cmd = command(card, item);
    let wrote = alsa.cset(card, &id(), item);
    let after = alsa
        .contents(card)
        .and_then(|t| clock_of(card, &parse_contents(&t)).map(|(c, _)| c));
    match (wrote, after) {
        (_, Ok(a)) if a.item == item => Ok(Some(card)),
        (Err(e), _) => Err(format!("`{cmd}` failed: {e}")),
        (Ok(()), Ok(a)) => Err(format!("`{cmd}` ran, but it still reads '{}'", a.item)),
        (Ok(()), Err(e)) => Err(format!("`{cmd}` ran, but it could not be read back: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alsa::tests::Fake;

    #[test]
    fn the_clock_follows_direct_mode_by_name() {
        let mut f = Fake::g6();
        // the fixture was read with Direct mode on and the owner's clock on 'Stereo Direct'
        assert_eq!(
            read_with(&mut f),
            Ok(ClockSource {
                card: 3,
                item: DIRECT.into()
            })
        );
        assert_eq!(follow_with(&mut f, true), Ok(None));
        assert!(f.writes.is_empty(), "nothing written when it is right");
        assert_eq!(follow_with(&mut f, false), Ok(Some(3)));
        assert_eq!(
            f.writes,
            [(
                3,
                "iface=MIXER,name=Speaker Clock Source".into(),
                "DSP Clock".into()
            )]
        );
        assert_eq!(read_with(&mut f).unwrap().item, DSP);
        assert_eq!(follow_with(&mut f, true), Ok(Some(3)));
        assert_eq!(f.writes[1].2, "Stereo Direct");
        assert_eq!(read_with(&mut f).unwrap().item, DIRECT);
    }

    #[test]
    fn the_command_is_by_control_and_item_name() {
        assert_eq!(
            command(3, DIRECT),
            "amixer -c 3 cset iface=MIXER,name='Speaker Clock Source' 'Stereo Direct'"
        );
        assert_eq!(item_for(false), "DSP Clock");
    }

    #[test]
    fn a_busy_device_is_an_error_that_names_the_command() {
        let mut f = Fake::g6();
        f.fail = Some("amixer: Control hw:3 element write error: Device or resource busy".into());
        let e = follow_with(&mut f, false).unwrap_err();
        assert_eq!(
            e,
            "`amixer -c 3 cset iface=MIXER,name='Speaker Clock Source' 'DSP Clock'` failed: amixer: Control hw:3 element write error: Device or resource busy"
        );
        assert_eq!(
            failure(false, &e),
            format!(
                "Direct mode was turned off on the G6, but the clock source was not set to 'DSP Clock' ({e}). Set it by hand or turn Direct mode on and off again."
            )
        );
    }

    #[test]
    fn a_write_that_does_not_stick_is_an_error() {
        let mut f = Fake::g6();
        f.ignore = true;
        let e = follow_with(&mut f, false).unwrap_err();
        assert!(
            e.ends_with("ran, but it still reads 'Stereo Direct'"),
            "{e}"
        );
    }

    #[test]
    fn a_missing_control_or_card_is_an_error() {
        let mut f = Fake::g6();
        f.text = f
            .text
            .replace("Speaker Clock Source", "Something Else Entirely");
        let e = follow_with(&mut f, true).unwrap_err();
        assert_eq!(
            e,
            "the G6's ALSA card 3 has no 'Speaker Clock Source' control"
        );
        assert!(f.writes.is_empty());
        let mut f = Fake::g6();
        f.cards.clear();
        assert!(
            read_with(&mut f)
                .unwrap_err()
                .contains("not among ALSA's sound cards")
        );
        assert!(follow_with(&mut f, true).is_err());
    }

    #[test]
    fn a_mismatch_is_told() {
        let c = ClockSource {
            card: 3,
            item: DSP.into(),
        };
        assert_eq!(c.matches(Some(true)), Some(false));
        assert_eq!(c.matches(Some(false)), Some(true));
        assert_eq!(c.matches(None), None);
    }
}
