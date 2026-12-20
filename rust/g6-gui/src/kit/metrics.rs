//! The sizes the pages are drawn at, in one place: the type scale, the controls' heights and the room between
//! things. Where the toolkit names a size (`tokens::Sizes`, a widget's own constant) it is the toolkit's, so a
//! control here is as high as the same control in the toolkit's settings dialog.

use mdshared_ui::tokens::Sizes;
use mdshared_ui::{dropdown, segments, toggle};

const T: Sizes = Sizes::DEFAULT;

// ---- text ---------------------------------------------------------------------------------------

/// A page's title. The toolkit's scale stops at a pane's heading, so this one is ours.
pub const SIZE_H2: f32 = 17.0;
/// A card's title.
pub const SIZE_CARD: f32 = T.text_heading;
/// A row's label.
pub const SIZE_LABEL: f32 = T.text;
/// Body text: a button, a dropdown, a segment.
pub const SIZE_BODY: f32 = T.text;
/// A reading beside a slider, a value.
pub const SIZE_VALUE: f32 = T.text_small;
/// Notes, captions, strip names.
pub const SIZE_SMALL: f32 = T.text_small;
/// The small capitals of a mixer group's title and a card's sub-heading.
pub const SIZE_CAPTION: f32 = 11.0;
/// The line pitch of a wrapped note.
pub const NOTE_LINE: f32 = 16.0;

// ---- controls -----------------------------------------------------------------------------------

pub const TOGGLE_W: f32 = toggle::TOGGLE_W;
pub const TOGGLE_H: f32 = toggle::TOGGLE_H;
/// A segmented choice.
pub const SEG_H: f32 = segments::SEGMENT_H;
/// A dropdown, a button and a slider's row.
pub const CTL_H: f32 = dropdown::DROPDOWN_H;
/// An icon button in a row (the gear, a mute).
pub const ICON_BTN: f32 = 28.0;
/// The widest a dropdown grows for its text; its menu shows the whole of each choice.
pub const DROPDOWN_MAX_W: f32 = 300.0;
/// The widest a slider's track gets in a row.
pub const SLIDER_MAX_W: f32 = 240.0;
/// The narrowest a slider's track may be squeezed to.
pub const SLIDER_MIN_W: f32 = 96.0;
/// The room between a slider and its reading.
pub const READING_GAP: f32 = 10.0;
/// The swatch of the colour row, and the room between it and its hex.
pub const SWATCH_W: f32 = 40.0;
pub const SWATCH_H: f32 = 24.0;
pub const SWATCH_GAP: f32 = 8.0;
/// A quick-pick swatch: its size and the room to the next.
pub const PICK: f32 = 20.0;
pub const PICK_GAP: f32 = 6.0;

// ---- rows ---------------------------------------------------------------------------------------

/// The height of a row: comfortable room above and below a 28 px control.
pub const ROW_H: f32 = 40.0;
/// The room between the longest label of a card and the controls' column.
pub const LABEL_GAP: f32 = 20.0;
/// The most a card's label column may take: half the row, and never more than [`LABEL_MAX`], so the controls keep
/// their room at the smallest window. A longer label is elided at the column; its control stays in the column.
pub const LABEL_SHARE: f32 = 0.5;
pub const LABEL_MAX: f32 = 320.0;
/// How far a row that belongs to the one above it (an endpoint's settings) is set in.
pub const CHILD_INDENT: f32 = 16.0;
/// The room a row's mute icon takes before its control.
pub const LEAD_W: f32 = 32.0;
/// The room a row's gear takes after its control.
pub const GEAR_W: f32 = 34.0;
/// A stacked row (a control under its label): the label's line, and the room under the control.
pub const STACK_HEAD: f32 = 28.0;
pub const STACK_FOOT: f32 = 10.0;
/// A sub-heading inside a card.
pub const SUB_H: f32 = 35.0;
/// Labelled controls side by side: the room between two, between a label and its control, and between lines.
pub const INLINE_GAP: f32 = 24.0;
pub const INLINE_LABEL_GAP: f32 = 8.0;
pub const INLINE_LINE_GAP: f32 = 8.0;

// ---- cards --------------------------------------------------------------------------------------

pub const CARD_PAD: f32 = 16.0;
/// A card's header, down to its line.
pub const CARD_HEAD: f32 = 46.0;
/// The room between the header's line and the first row.
pub const CARD_HEAD_GAP: f32 = 4.0;
/// The top padding of a card with no header.
pub const BARE_TOP: f32 = 10.0;
pub const CARD_FOOT: f32 = 8.0;
pub const GRID_GAP: f32 = 12.0;
/// The narrowest column of the cards' grid.
pub const COL_MIN: f32 = 280.0;
/// A mixer group: its height, its header, and its strips' least widths.
pub const RACK_H: f32 = 340.0;
/// The least a group is as high as in a small window: its fader still has about 60 px (80 with a level meter).
pub const RACK_MIN_H: f32 = 220.0;
pub const RACK_HEAD: f32 = 34.0;
pub const RACK_PAD: f32 = 12.0;
pub const STRIP_W: f32 = 60.0;
pub const MASTER_STRIP_W: f32 = 92.0;
