//! The icons the toolkit's `glyph` module doesn't have, or draws another way than this window (a speaker and its mute,
//! a four-pointed star, an endpoint's cog): our drawings in its format (a 16 grid, strokes of 1.25, round ends,
//! nothing filled). Every other icon is taken from `glyph`.

pub const SPARK: &str = "M8 1.5l1.6 4.9 4.9 1.6-4.9 1.6L8 14.5l-1.6-4.9L1.5 8l4.9-1.6z";
pub const SPEAKER: &str =
    "M2.5 6.2h2.3L8 3.5v9L4.8 9.8H2.5zM10.5 6a2.8 2.8 0 0 1 0 4M12.3 4.2a5.4 5.4 0 0 1 0 7.6";
pub const MUTED: &str = "M2.5 6.2h2.3L8 3.5v9L4.8 9.8H2.5zM10.8 6.2l3.2 3.6M14 6.2l-3.2 3.6";
/// A cog: an endpoint's settings.
pub const GEAR: &str = "M8 6a2 2 0 1 0 0 4a2 2 0 1 0 0-4zM6.9 1.5h2.2l.35 1.8 1.3.75 1.75-.6 1.1 1.9-1.4 1.2v1.5l1.4 1.2-1.1 1.9-1.75-.6-1.3.75-.35 1.8H6.9l-.35-1.8-1.3-.75-1.75.6-1.1-1.9 1.4-1.2V7.25l-1.4-1.2 1.1-1.9 1.75.6 1.3-.75z";
