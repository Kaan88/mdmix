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

/// The `id` argument amixer takes for the control: by interface and name (Linux, and the tests).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn id() -> String {
    format!("iface=MIXER,name={CONTROL}")
}

/// The command that sets the clock source to `item`, as a shell takes it (the dry run prints it; the backend runs
/// the same arguments).
pub fn command(card: u32, item: &str) -> String {
    format!("amixer -c {card} cset iface=MIXER,name='{CONTROL}' '{item}'")
}

/// Why the clock source did not (verifiably) follow Direct mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockError {
    pub why: String,
    /// The write went out and `amixer` took it, but reading it back failed: it may well be set.
    pub unverified: bool,
    /// Left alone because the G6 did not confirm the Direct mode it was sent (no answer after settling): the
    /// clock source's item then, where known. The next read that gives Direct mode repairs it (the window's heal).
    pub unconfirmed: Option<Option<String>>,
}

impl ClockError {
    /// Not set: refused before the write, or the write failed or did not take.
    pub fn not_set(why: impl Into<String>) -> ClockError {
        ClockError {
            why: why.into(),
            unverified: false,
            unconfirmed: None,
        }
    }

    /// Left alone because the G6 did not confirm Direct mode; `left_at` is the clock source's item, where known.
    pub fn unconfirmed(why: impl Into<String>, left_at: Option<&str>) -> ClockError {
        ClockError {
            why: why.into(),
            unverified: false,
            unconfirmed: Some(left_at.map(str::to_string)),
        }
    }
}

impl From<String> for ClockError {
    fn from(why: String) -> ClockError {
        ClockError::not_set(why)
    }
}

/// The error for a Direct mode change that went out to the G6 while the clock source did not follow (or could not
/// be seen to).
pub fn failure(direct: bool, e: &ClockError) -> String {
    let (on, item, why) = (if direct { "on" } else { "off" }, item_for(direct), &e.why);
    if let Some(left) = &e.unconfirmed {
        let left = left
            .as_deref()
            .map_or_else(|| "as it was".to_string(), |l| format!("at '{l}'"));
        return format!(
            "Direct mode {on} was sent to the G6, but it could not be confirmed ({why}); the clock source was left {left}."
        );
    }
    if e.unverified {
        return format!(
            "Direct mode was turned {on} on the G6 and the clock source was sent '{item}', but it could not be verified ({why}). `g6 --status` shows it."
        );
    }
    format!(
        "Direct mode was turned {on} on the G6, but the clock source was not set to '{item}' ({why}). {}",
        if direct {
            "Until it is, ALSA refuses 352.8 kHz and higher rates."
        } else {
            "Set it by hand or turn Direct mode on and off again."
        }
    )
}

/// How often, and how far apart, the G6 is asked for its Direct mode after a change before the clock follows: a
/// G6 still settling answers the old value for a moment, so one opposite answer is not taken as a refusal.
pub const POLL_TRIES: usize = 10;
/// The gap between two of those asks.
pub const POLL_GAP: std::time::Duration = std::time::Duration::from_millis(100);

/// Turns a clock source mismatch found on a read (Direct mode known, the clock on the other item) into one fix:
/// the first read of a mismatch asks for the clock to be set, later reads of the same mismatch don't, so a fix
/// that failed is not retried on every refresh. A read that matches forgets, so a later drift is fixed again.
#[derive(Clone, Debug, Default)]
pub struct Healer {
    tried: Option<(bool, String)>,
}

impl Healer {
    /// After a read of Direct mode and the clock source: `Some(direct)` when the clock should be set to follow it.
    pub fn after_read(&mut self, direct: Option<bool>, clock: Option<&str>) -> Option<bool> {
        let (d, item) = (direct?, clock?);
        if item == item_for(d) {
            self.tried = None;
            return None;
        }
        let key = (d, item.to_string());
        if self.tried.as_ref() == Some(&key) {
            return None;
        }
        self.tried = Some(key);
        Some(d)
    }
}

/// The checks before the clock source is changed for a Direct mode change to `want`, from what was read of the
/// G6s over HID: how many there are (one, several, or `None`, unknown) and the Direct mode the G6 reads now after
/// settling (`None`: no answer). They fail closed: the clock source changes only for one G6 that reads back what was
/// sent. Several G6s, or a count that can't be read, leave it alone (nothing tells which card goes with the G6 that got
/// Direct mode); so does a G6 that reads the opposite (it did not take it), or one that gives no answer (unconfirmed;
/// `current`, the clock source's item now, goes in the message). The window's heal sets it once a later read gives
/// Direct mode.
pub fn guard(
    want: bool,
    hid_g6s: Option<usize>,
    direct_now: Option<bool>,
    current: Option<&str>,
) -> Result<(), ClockError> {
    match hid_g6s {
        Some(1) => {}
        // none found over HID (gone since the write): nothing to follow either
        None | Some(0) => {
            return Err(ClockError::not_set(
                "the connected G6s could not be counted, so the clock source was left alone",
            ));
        }
        Some(n) => {
            return Err(ClockError::not_set(format!(
                "{n} G6s are connected and mdmix can't tell which one's clock source goes with the one it set, so the clock source was left alone"
            )));
        }
    }
    if direct_now.is_none() {
        return Err(ClockError::unconfirmed(
            "the G6 gave no Direct mode after the write",
            current,
        ));
    }
    if direct_now == Some(!want) {
        return Err(ClockError::not_set(format!(
            "the G6 reads Direct mode {} right after it was turned {}, so the clock source was left alone",
            if want { "off" } else { "on" },
            if want { "on" } else { "off" }
        )));
    }
    Ok(())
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
pub fn follow(direct: bool) -> Result<Option<u32>, ClockError> {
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
use crate::alsa::{Alsa, Control, g6_cards, g6_controls, parse_contents};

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
pub(crate) fn follow_with(alsa: &mut dyn Alsa, direct: bool) -> Result<Option<u32>, ClockError> {
    let item = item_for(direct);
    let cards = g6_cards(alsa);
    if cards.len() > 1 {
        return Err(ClockError::not_set(format!(
            "{} G6s are among ALSA's cards ({}) and mdmix can't tell which one got Direct mode, so the clock source was left alone",
            cards.len(),
            cards
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let (card, controls) = g6_controls(alsa)?;
    let (now, ctl) = clock_of(card, &controls)?;
    if now.item == item {
        return Ok(None);
    }
    if !ctl.items.iter().any(|i| i == item) {
        return Err(ClockError::not_set(format!(
            "'{CONTROL}' on ALSA card {card} has no item '{item}', only {}",
            ctl.items
                .iter()
                .map(|i| format!("'{i}'"))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let cmd = command(card, item);
    let wrote = alsa.cset(card, &id(), item);
    let after = alsa
        .cget(card, &id())
        .and_then(|t| clock_of(card, &parse_contents(&t)).map(|(c, _)| c));
    match (wrote, after) {
        (_, Ok(a)) if a.item == item => Ok(Some(card)),
        (Err(e), _) => Err(ClockError::not_set(format!("`{cmd}` failed: {e}"))),
        (Ok(()), Ok(a)) => Err(ClockError::not_set(format!(
            "`{cmd}` ran, but it still reads '{}'",
            a.item
        ))),
        (Ok(()), Err(e)) => Err(ClockError {
            why: format!("`{cmd}` ran, but reading it back failed: {e}"),
            unverified: true,
            unconfirmed: None,
        }),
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
        assert!(!e.unverified);
        assert_eq!(
            e.why,
            "`amixer -c 3 cset iface=MIXER,name='Speaker Clock Source' 'DSP Clock'` failed: amixer: Control hw:3 element write error: Device or resource busy"
        );
        assert_eq!(
            failure(false, &e),
            format!(
                "Direct mode was turned off on the G6, but the clock source was not set to 'DSP Clock' ({}). Set it by hand or turn Direct mode on and off again.",
                e.why
            )
        );
    }

    #[test]
    fn a_write_that_does_not_stick_is_an_error() {
        let mut f = Fake::g6();
        f.ignore = true;
        let e = follow_with(&mut f, false).unwrap_err();
        assert!(!e.unverified);
        assert!(
            e.why.ends_with("ran, but it still reads 'Stereo Direct'"),
            "{e:?}"
        );
    }

    #[test]
    fn a_write_that_can_not_be_read_back_is_unverified_not_unset() {
        let mut f = Fake::g6();
        f.unreadable_after_write = true;
        let e = follow_with(&mut f, false).unwrap_err();
        assert!(e.unverified, "{e:?}");
        assert!(e.why.contains("reading it back failed"), "{e:?}");
        let text = failure(false, &e);
        assert!(
            text.starts_with("Direct mode was turned off on the G6 and the clock source was sent 'DSP Clock', but it could not be verified ("),
            "{text}"
        );
        assert!(!text.contains("was not set"), "{text}");
    }

    #[test]
    fn two_g6_cards_leave_the_clock_alone() {
        let mut f = Fake::g6();
        f.cards.push((5, "041e:3256".into()));
        let e = follow_with(&mut f, false).unwrap_err();
        assert!(
            e.why.starts_with("2 G6s are among ALSA's cards (3, 5)"),
            "{e:?}"
        );
        assert!(f.writes.is_empty());
    }

    #[test]
    fn the_guard_fails_closed() {
        // one G6 that reads back what was sent: the clock follows
        assert_eq!(guard(true, Some(1), Some(true), Some(DSP)), Ok(()));
        // several, or a count that can't be read: left alone
        let e = guard(true, Some(2), Some(true), Some(DSP)).unwrap_err();
        assert!(e.why.starts_with("2 G6s are connected"), "{e:?}");
        let e = guard(true, None, Some(true), Some(DSP)).unwrap_err();
        assert!(e.why.contains("could not be counted"), "{e:?}");
        assert_eq!(e.unconfirmed, None);
        let e = guard(true, Some(0), Some(true), Some(DSP)).unwrap_err();
        assert!(e.why.contains("could not be counted"), "{e:?}");
        // the opposite: it did not take
        let e = guard(true, Some(1), Some(false), Some(DSP)).unwrap_err();
        assert_eq!(
            e.why,
            "the G6 reads Direct mode off right after it was turned on, so the clock source was left alone"
        );
        // no answer: unconfirmed, the clock left where it is
        let e = guard(true, Some(1), None, Some(DSP)).unwrap_err();
        assert_eq!(e.unconfirmed, Some(Some(DSP.to_string())));
        assert_eq!(
            failure(true, &e),
            "Direct mode on was sent to the G6, but it could not be confirmed (the G6 gave no Direct mode after the write); the clock source was left at 'DSP Clock'."
        );
        let e = guard(false, Some(1), None, None).unwrap_err();
        assert!(failure(false, &e).ends_with("the clock source was left as it was."));
    }

    #[test]
    fn a_missing_control_or_card_is_an_error() {
        let mut f = Fake::g6();
        f.text = f
            .text
            .replace("Speaker Clock Source", "Something Else Entirely");
        let e = follow_with(&mut f, true).unwrap_err();
        assert_eq!(
            e.why,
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
    fn a_mismatch_is_fixed_once_per_mismatch() {
        let mut h = Healer::default();
        // unknown Direct mode or clock: nothing to do
        assert_eq!(h.after_read(None, Some(DSP)), None);
        assert_eq!(h.after_read(Some(true), None), None);
        // Direct mode on with DSP Clock: fix it, once
        assert_eq!(h.after_read(Some(true), Some(DSP)), Some(true));
        assert_eq!(h.after_read(Some(true), Some(DSP)), None);
        assert_eq!(h.after_read(Some(true), Some(DSP)), None);
        // a matching read forgets; a later drift is fixed again
        assert_eq!(h.after_read(Some(true), Some(DIRECT)), None);
        assert_eq!(h.after_read(Some(true), Some(DSP)), Some(true));
        // another mismatch is another fix
        assert_eq!(h.after_read(Some(false), Some(DIRECT)), Some(false));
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
