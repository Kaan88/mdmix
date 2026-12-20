//! The icons this window draws another way than the toolkit's `glyph` module (a four-pointed star, an endpoint's cog):
//! our drawings in its format (a 16 grid, strokes of 1.25, round ends, nothing filled). Every other icon is taken
//! from `glyph`.

pub const SPARK: &str = "M8 1.5l1.6 4.9 4.9 1.6-4.9 1.6L8 14.5l-1.6-4.9L1.5 8l4.9-1.6z";
/// A cog: an endpoint's settings.
pub const GEAR: &str = "M8 6a2 2 0 1 0 0 4a2 2 0 1 0 0-4zM6.9 1.5h2.2l.35 1.8 1.3.75 1.75-.6 1.1 1.9-1.4 1.2v1.5l1.4 1.2-1.1 1.9-1.75-.6-1.3.75-.35 1.8H6.9l-.35-1.8-1.3-.75-1.75.6-1.1-1.9 1.4-1.2V7.25l-1.4-1.2 1.1-1.9 1.75.6 1.3-.75z";
