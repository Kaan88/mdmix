//! The G6 protocol with no I/O: the bytes of every write, the status queries and their parsers, SBC's EQ presets, SBX profiles
//! and the host-driven lighting effects. The facts come from captures of Sound Blaster Command (`payloads/raw`,
//! summarised in `doc/protocol.md`); `tests/vectors/` and the unit tests pin the bytes.

#![forbid(unsafe_code)]

pub mod commands;
pub mod curves;
pub mod effects;
pub mod eq_presets;
mod eq_presets_table;
pub mod memory;
pub mod model;
pub mod numtext;
pub mod params;
pub mod plan;
pub mod sbx_profiles;
mod sbx_profiles_table;
pub mod status;
pub mod wire;
