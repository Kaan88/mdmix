//! SBC's SBX profiles (Gaming, Music, Movie, ...). Like the EQ presets, the G6 stores no profile: SBC writes the SBX
//! switches and levels a profile holds, so a profile here is only data, a name lookup and the writes it stands for.
//!
//! A profile file (`%ProgramData%/Creative/SBCommand/Product/G6/Profiles/*.json`) holds, for speakers (settings
//! type 0) and headphones (type 1): Surround, Crystalizer, Bass, Smart Volume and Dialog+ (switch and 0..1 level),
//! the Smart Volume mode, Scout Mode and the SBX master switch. All of that is written. Left out: Bass `XOver`
//! (80 Hz in every profile, SBC never sends another value, see doc/parity.md) and `SubWooferGain` (false in every
//! profile, no write known); the files hold no EQ.

use crate::eq_presets::fold;
use crate::model::{ModeSwitch, Output, SbxControl, SmartVolumeMode};
use crate::numtext::quoted;
use crate::plan::Action;
use crate::sbx_profiles_table::TABLE;
use crate::wire::{ProtoError, refuse};

/// What a profile sets for one output.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SbxProfile {
    /// (switch, level in percent) in [`SbxControl::ALL`] order.
    pub effects: [(bool, i64); 5],
    pub smart_volume_mode: SmartVolumeMode,
    pub scout_mode: bool,
    pub sbx: bool,
}

impl SbxProfile {
    /// The writes, in order: each effect's switch, then its level (Smart Volume's mode before its level, since
    /// SBC's Normal mode write also sets the level to 50 %), then Scout Mode and SBX, whichever is switched on last.
    pub fn actions(&self) -> Vec<Action> {
        let mut v = Vec::new();
        for (f, (on, level)) in SbxControl::ALL.into_iter().zip(self.effects) {
            v.push(Action::SbxSwitch(f, on));
            if f == SbxControl::SmartVolume {
                v.push(Action::SmartVolumeMode(self.smart_volume_mode));
            }
            v.push(Action::SbxLevel(f, level));
        }
        let mut modes = [
            (ModeSwitch::Sbx, self.sbx),
            (ModeSwitch::ScoutMode, self.scout_mode),
        ];
        modes.sort_by_key(|(_, on)| *on);
        v.extend(modes.map(|(which, on)| Action::ModeSwitch(which, on)));
        v
    }
}

/// The profile names, in SBC's list order.
pub fn profile_ids() -> impl Iterator<Item = &'static str> {
    TABLE.iter().map(|(id, _, _)| *id)
}

/// The profile `name` stands for, matched loosely ("adventure and action", "AdventureAndAction").
pub fn find_sbx_profile(name: &str) -> Result<&'static str, ProtoError> {
    let want = fold(name);
    match profile_ids().find(|id| fold(id) == want) {
        Some(id) => Ok(id),
        None => refuse(format!(
            "unknown SBX profile {}, expected one of {}",
            quoted(name),
            profile_ids().collect::<Vec<_>>().join(", ")
        )),
    }
}

/// A profile's settings for `output`.
pub fn sbx_profile(name: &str, output: Output) -> Result<SbxProfile, ProtoError> {
    let id = find_sbx_profile(name)?;
    let (_, speakers, headphones) = TABLE.iter().find(|(i, _, _)| *i == id).expect("found");
    Ok(match output {
        Output::Speakers => *speakers,
        Output::Headphones => *headphones,
    })
}

/// Every profile as (name, speakers, headphones).
pub fn all() -> &'static [(&'static str, SbxProfile, SbxProfile)] {
    &TABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_loosely() {
        assert_eq!(
            find_sbx_profile("adventure and action").unwrap(),
            "AdventureAndAction"
        );
        assert_eq!(find_sbx_profile("GAMING").unwrap(), "Gaming");
        let e = find_sbx_profile("Nope").unwrap_err().to_string();
        assert!(e.contains("unknown SBX profile 'Nope'") && e.contains("Gaming, Music, Movie"));
    }

    #[test]
    fn gaming_writes_every_switch_and_level() {
        let p = sbx_profile("Gaming", Output::Speakers).unwrap();
        let a = p.actions();
        assert_eq!(a.len(), 5 * 2 + 1 + 2);
        assert_eq!(a[0], Action::SbxSwitch(SbxControl::Surround, true));
        assert_eq!(a[1], Action::SbxLevel(SbxControl::Surround, 12));
        assert_eq!(a[7], Action::SmartVolumeMode(SmartVolumeMode::Normal));
        assert_eq!(a[8], Action::SbxLevel(SbxControl::SmartVolume, 74));
        // Scout Mode off before SBX on
        assert_eq!(a[11], Action::ModeSwitch(ModeSwitch::ScoutMode, false));
        assert_eq!(a[12], Action::ModeSwitch(ModeSwitch::Sbx, true));
    }

    #[test]
    fn some_profiles_differ_by_output() {
        let s = sbx_profile("Movie", Output::Speakers).unwrap();
        let h = sbx_profile("Movie", Output::Headphones).unwrap();
        assert_ne!(s, h);
    }
}
