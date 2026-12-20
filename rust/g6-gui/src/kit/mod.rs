//! The drawing kit of the pages: what the toolkit's widgets are given to draw a device control, the rows and cards
//! the pages are made of, and the regions a frame records.
//!
//! - [`hit`]: what a click on a region does, why a control writes nothing, and the regions of a frame.
//! - [`env`]: the frame's state (colours, model, pointer, focus, animator) and the gate a bound control passes.
//! - [`metrics`]: every size and gap, in one place.
//! - [`widgets`]: the toolkit's controls drawn from that state. No pixels of a control are drawn in this crate
//!   where the toolkit has the control.
//! - [`bipolar`]: the one control the toolkit lacks here, a slider filled from its middle.
//! - [`row`]: a card's rows as data, laid out with the toolkit's `layout::Flex`.
//! - [`card`]: cards and the grid they flow in.
//!
//! A device control is bound ([`Bind`]) to the [`crate::intent::Setting`] it writes, and its regions then carry
//! the value a click asks for ([`Hit::Set`]), the slider to take hold of ([`Hit::Slide`]) or the dropdown to open
//! ([`Hit::Open`]). One the window doesn't write is inert, and its region says why ([`Hit::Inert`] and [`Why`]),
//! for the pointer's tip.

pub mod bipolar;
pub mod card;
pub mod env;
pub mod hit;
pub mod metrics;
pub mod row;
pub mod widgets;

pub use card::{Card, Draw, Part, flow, strip_widths};
#[cfg(test)]
pub use card::{place, rack_width};
pub use env::Env;
#[cfg(test)]
pub use hit::Side;
pub use hit::{ALL_SPEAKERS, Bind, Focus, Hit, Hits, Job, Place, Saved, Stop, Why, Zone};
pub use metrics::*;
pub use row::{Ctl, Item, RowSpec, dd, row, seg, seg_hit, value};
pub use widgets::{SliderKind, Tone, chrome_pal, dimmed};
