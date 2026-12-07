//! SBC's equalizer presets. The G6 stores no preset: SBC writes the preamp and the ten bands of the chosen curve, so
//! a preset here is only data and a name lookup.

use crate::eq_presets_table::TABLE;
use crate::model::Output;
use crate::numtext::quoted;
use crate::params::EQ_BAND_LABELS;
use crate::wire::{ProtoError, refuse};

/// The preset names, in SBC's list order.
pub fn preset_ids() -> impl Iterator<Item = &'static str> {
    TABLE.iter().map(|(id, _, _)| *id)
}

/// Letters and digits only, lower case: "hip hop", "Hip-Hop" and "HIPHOP" all name the same preset.
pub(crate) fn fold(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The preset `name` stands for, matched loosely (see [`fold`]).
pub fn find_eq_preset(name: &str) -> Result<&'static str, ProtoError> {
    let want = fold(name);
    match preset_ids().find(|id| fold(id) == want) {
        Some(id) => Ok(id),
        None => refuse(format!(
            "unknown EQ preset {}, expected one of {}",
            quoted(name),
            preset_ids().collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Ten (band label, gain in dB) pairs.
pub type PresetBands = [(&'static str, f64); 10];

/// A preset's preamp and bands for `output` (a few presets have their own headphone curve).
pub fn eq_preset_values(name: &str, output: Output) -> Result<(f64, PresetBands), ProtoError> {
    let id = find_eq_preset(name)?;
    let (_, speakers, headphones) = TABLE.iter().find(|(i, _, _)| *i == id).expect("found");
    let v = match output {
        Output::Speakers => speakers,
        Output::Headphones => headphones,
    };
    Ok((v[0], std::array::from_fn(|i| (EQ_BAND_LABELS[i], v[i + 1]))))
}

/// Every preset as (name, speaker curve, headphone curve), each curve the preamp then the ten bands.
pub fn all() -> &'static [(&'static str, [f64; 11], [f64; 11])] {
    &TABLE
}
