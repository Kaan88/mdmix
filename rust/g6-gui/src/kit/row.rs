//! The rows of a card: a label, its control, and what goes with them (a badge, a mute, a gear), described as data
//! ([`RowSpec`], [`Item`]) and laid out with the toolkit's `layout::Flex`.
//!
//! The rows of a card are a grid of four columns: the labels, a leading icon (a mute), the controls and a trailing
//! icon (the gear). The label column is as wide as the longest label of the card and no wider, so every control of
//! the card starts on one line; nothing is a fixed number of pixels from the card's edge. The column takes at most
//! its share of the row ([`LABEL_SHARE`], [`LABEL_MAX`]): a longer label gets a line of its own with the control under
//! it, and so does a control that does not fit beside the column. No label is cut short. The rows set in under another
//! row (a sub-option, an endpoint's settings behind its gear) share the card's control column (their labels set in by
//! the indent) where their labels fit it, and have a wider one of their own where they don't: they never widen the
//! card's, so opening them does not move the rows above.

use crate::access::Kind as AccessKind;
use crate::os::Os;
use mdshared_ui::controls::button::Kind;
use mdshared_ui::focus::draw_ring;
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::layout::{Align, Flex, Item as Cell};
use mdshared_ui::theme::Palette;

use super::env::Env;
use super::hit::{Bind, Focus, Hit, Job, Why};
use super::metrics::*;
use super::widgets::{self, SliderKind, Tone};

/// What sits after a row's label.
#[derive(Clone, Debug)]
pub enum Ctl {
    Toggle(Option<bool>, Bind),
    /// A segmented choice. `live` makes each segment a hit (`Hit` built from its index) for the app's own settings;
    /// `bind` makes each segment write its value (`Setting::seg_val`).
    Seg {
        labels: Vec<String>,
        sel: Option<usize>,
        live: Option<fn(usize) -> Hit>,
        bind: Bind,
    },
    /// A slider with its reading. `frac` is 0 to 1, `None` when the value is not known.
    Slider {
        frac: Option<f32>,
        reading: String,
        from_middle: bool,
        bind: Bind,
    },
    /// A dropdown showing `text`, wide enough for the widest of `options` as well.
    Dropdown {
        text: String,
        options: Vec<String>,
        bind: Bind,
    },
    /// A colour: a swatch of it and its hex (`#1a2b3c`), which a click opens the picker from. `rgb` is `None` when
    /// nothing has been set from here in this session (the G6 can't be asked which colour it shows).
    Colour {
        rgb: Option<[u8; 3]>,
        hex: String,
        bind: Bind,
    },
    /// A row of swatches: a click writes that colour at once.
    Swatches {
        colours: Vec<[u8; 3]>,
        bind: Bind,
    },
    /// Text: a number, a version.
    Value {
        text: String,
        mono: bool,
    },
    Button {
        label: String,
        hit: Hit,
    },
}

#[derive(Clone, Debug)]
pub struct RowSpec {
    pub label: String,
    /// What the row is for: the tip of its label.
    pub help: String,
    pub ctl: Ctl,
    /// A setting that belongs to the row above (an endpoint's settings): set in, in a grid of its own.
    pub child: bool,
    pub badge: Option<(String, Tone)>,
    /// A mute drawn as a speaker icon right before the control: whether it is muted, and the setting a click writes.
    pub mute: Option<(Option<bool>, Bind)>,
    /// A gear after the control that opens the Windows settings of this endpoint (`model::OS_ENDPOINTS`), and
    /// whether they are open.
    pub gear: Option<(u8, bool)>,
    /// The row does not depend on its card's switch: it is drawn in full on a card that is drawn faint.
    pub own: bool,
}

/// One labelled control of an [`Item::Inline`].
#[derive(Clone, Debug)]
pub struct Inline {
    pub label: String,
    /// The tip of the label and of the control.
    pub help: String,
    pub ctl: Ctl,
}

// Built by `Item::inline` in the app; these two are the tests' (a pair with tips of their own).
#[cfg(test)]
impl Inline {
    pub fn new(label: &str, ctl: Ctl) -> Inline {
        Inline {
            label: label.into(),
            help: String::new(),
            ctl,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Item {
    Row(RowSpec),
    /// A small heading inside a card, and what the rows under it are for (its tip; may be empty).
    Sub(String, String),
    /// A line of small text.
    Note(String),
    /// Labelled controls side by side, wrapping onto more lines when the card is narrow.
    Inline(Vec<Inline>),
}

pub fn row(label: &str, ctl: Ctl) -> RowSpec {
    RowSpec {
        label: label.into(),
        help: String::new(),
        ctl,
        child: false,
        badge: None,
        mute: None,
        gear: None,
        own: false,
    }
}

impl Item {
    /// Labelled controls side by side, none with a tip of its own.
    pub fn inline(parts: Vec<(String, Ctl)>) -> Item {
        Item::Inline(
            parts
                .into_iter()
                .map(|(label, ctl)| Inline {
                    label,
                    help: String::new(),
                    ctl,
                })
                .collect(),
        )
    }
}

impl RowSpec {
    pub fn help(mut self, h: &str) -> RowSpec {
        self.help = h.into();
        self
    }
    pub fn child(mut self) -> RowSpec {
        self.child = true;
        self
    }
    /// The row's mute, as a speaker icon before its control.
    pub fn mute(mut self, muted: Option<bool>, bind: Bind) -> RowSpec {
        self.mute = Some((muted, bind));
        self
    }
    /// The gear of endpoint `i`, `open` while its settings show under the row.
    pub fn gear(mut self, i: u8, open: bool) -> RowSpec {
        self.gear = Some((i, open));
        self
    }
    pub fn badge(mut self, text: &str, tone: Tone) -> RowSpec {
        self.badge = Some((text.into(), tone));
        self
    }
    /// Drawn in full also while its card is off ([`RowSpec::own`]).
    pub fn own(mut self) -> RowSpec {
        self.own = true;
        self
    }
    pub fn item(self) -> Item {
        Item::Row(self)
    }
}

pub fn seg(labels: &[&str], sel: Option<usize>, bind: Bind) -> Ctl {
    Ctl::Seg {
        labels: labels.iter().map(|s| s.to_string()).collect(),
        sel,
        live: None,
        bind,
    }
}

/// A dropdown showing `text` that is wide enough for the longest of `options` (and `text`), up to
/// [`DROPDOWN_MAX_W`]; a longer text is elided.
pub fn dd(text: impl Into<String>, options: &[&str], bind: Bind) -> Ctl {
    Ctl::Dropdown {
        text: text.into(),
        options: options.iter().map(|s| s.to_string()).collect(),
        bind,
    }
}

pub fn value(text: impl Into<String>) -> Ctl {
    Ctl::Value {
        text: text.into(),
        mono: false,
    }
}

/// The region of segment `k` of a bound choice: the value it writes, or why it writes nothing.
pub fn seg_hit(env: &Env, bind: Bind, k: usize) -> Hit {
    match env.gate(bind) {
        Err(why) => Hit::Inert(why),
        Ok(s) => match s.seg_val(k) {
            // The chosen one is there already: a click on it asks for what the G6 has, which sends nothing.
            Some(v) => Hit::Set(s, v),
            None => Hit::Inert(Why::NoWrite),
        },
    }
}

/// The width of a row of `n` quick-pick swatches.
pub fn swatches_w(n: usize) -> f32 {
    n as f32 * PICK + n.saturating_sub(1) as f32 * PICK_GAP
}

/// The width a dropdown wants: the widest of its shown text and its options, measured.
fn dropdown_want(p: &mut Painter, text: &str, options: &[String]) -> f32 {
    options
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(text))
        .map(|t| widgets::dropdown_w(p, t))
        .fold(90.0_f32, f32::max)
        .min(DROPDOWN_MAX_W)
}

/// What a control wants of a row: its width, and the least it can be squeezed to.
fn ctl_size(p: &mut Painter, ctl: &Ctl) -> (f32, f32) {
    match ctl {
        Ctl::Toggle(..) => (TOGGLE_W, TOGGLE_W),
        Ctl::Seg { labels, .. } => {
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let w = widgets::segments_w(p, &refs);
            (w, w)
        }
        Ctl::Slider { reading, .. } => {
            let rw = READING_GAP + widgets::reading_w(p, reading);
            (SLIDER_MAX_W + rw, SLIDER_MIN_W + rw)
        }
        Ctl::Dropdown { text, options, .. } => {
            let w = dropdown_want(p, text, options);
            (w, w.min(130.0))
        }
        Ctl::Colour { hex, .. } => {
            let w = SWATCH_W + SWATCH_GAP + p.measure(Face::Mono, SIZE_VALUE, hex).ceil();
            (w, w)
        }
        Ctl::Swatches { colours, .. } => {
            let w = swatches_w(colours.len());
            (w, w)
        }
        Ctl::Value { text, mono } => {
            let face = if *mono { Face::Mono } else { Face::Ui };
            let w = p.measure(face, SIZE_VALUE, text).ceil() + 1.0;
            (w, w.min(60.0))
        }
        Ctl::Button { label, .. } => {
            let w = widgets::button_w(p, label);
            (w, w)
        }
    }
}

/// The least width a control has beside its label: with its text whole. A dropdown's longest names stop at
/// [`DROPDOWN_MAX_W`]. Under the label it can be squeezed further ([`ctl_size`]), when the card has no more room.
fn beside_w(p: &mut Painter, ctl: &Ctl) -> f32 {
    match ctl {
        // A short text beside long options: the field is no narrower than its cell can be.
        Ctl::Dropdown { text, .. } => widgets::dropdown_w(p, text)
            .min(DROPDOWN_MAX_W)
            .max(ctl_size(p, ctl).1),
        Ctl::Value { .. } => ctl_size(p, ctl).0,
        _ => ctl_size(p, ctl).1,
    }
}

/// A control's cell in a row: as wide as it wants, squeezed no further than its least.
fn ctl_cell(p: &mut Painter, ctl: &Ctl) -> Cell {
    let (want, min) = ctl_size(p, ctl);
    Cell::fixed(want).min(min).shrink(1.0)
}

/// The width of a row's label and its badge, on one line.
fn label_w(p: &mut Painter, r: &RowSpec) -> f32 {
    let badge = r
        .badge
        .as_ref()
        .map_or(0.0, |(t, _)| widgets::badge_w(p, t) + 8.0);
    p.measure(Face::Ui, SIZE_LABEL, &r.label).ceil() + badge
}

/// The width of a column for `labels` (each with its gap) that may take `cap`: the widest label that fits. One that
/// doesn't goes over its control, so it is not made room for.
fn column(labels: &[f32], cap: f32) -> f32 {
    let fits = labels.iter().copied().filter(|w| *w <= cap);
    match fits.reduce(f32::max) {
        Some(w) => w,
        None if labels.is_empty() => 0.0,
        None => cap.max(0.0),
    }
}

/// The columns the rows of one grid share: the labels' width (with the room after it) and whether there is a
/// leading icon column.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Columns {
    /// The label column, the room before the controls included. Zero when no row of the grid has a label.
    label: f32,
    /// Some row of the grid has a mute: every slider of the grid keeps its room, so they start together.
    lead: bool,
}

/// The two grids of a list of items: the rows of the card, and the rows set in under one of them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grids {
    main: Columns,
    child: Columns,
}

impl Grids {
    /// Measures the labels of `items` for a card `inner_w` wide inside.
    pub fn of(p: &mut Painter, items: &[Item], inner_w: f32) -> Grids {
        let mut g = Grids::default();
        // Of the main rows and of the ones set in: the labels, and the widest a control (with its mute and gear) is at
        // its natural size.
        let mut labels = [Vec::new(), Vec::new()];
        let mut need = [0.0f32; 2];
        for it in items {
            let Item::Row(r) = it else { continue };
            let k = usize::from(r.child);
            let cols = if r.child { &mut g.child } else { &mut g.main };
            cols.lead |= r.mute.is_some();
            let extra = if r.mute.is_some() { LEAD_W } else { 0.0 }
                + if r.gear.is_some() { GEAR_W } else { 0.0 };
            need[k] = need[k].max(ctl_size(p, &r.ctl).0 + extra);
            if !r.label.is_empty() {
                labels[k].push(label_w(p, r) + LABEL_GAP);
            }
        }
        // A column is the longest label's, up to its share of the row or what the widest control leaves, whichever is
        // more (a card of switches gives its labels the room).
        let cap = |w: f32, need: f32| label_cap(w).max((w - need).min(LABEL_MAX));
        g.main.label = column(&labels[0], cap(inner_w, need[0]));
        // The sub-rows' controls start with the card's, or further right when their own labels need it.
        let own = column(&labels[1], cap(inner_w - CHILD_INDENT, need[1]));
        g.child.label = own.max(g.main.label - CHILD_INDENT);
        g
    }

    fn for_row(&self, r: &RowSpec) -> Columns {
        if r.child { self.child } else { self.main }
    }
}

/// The widest a label column may be in a row `w` wide: its share, and never more than [`LABEL_MAX`].
pub fn label_cap(w: f32) -> f32 {
    (w * LABEL_SHARE).clamp(0.0, LABEL_MAX)
}

/// Where a row puts its parts.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RowLay {
    h: f32,
    label: Rect,
    /// What the label's text and its badge may take of `label`.
    room: f32,
    /// The mute's cell (empty without one).
    lead: Rect,
    ctl: Rect,
    gear: Rect,
}

/// Lays a row out at `x`, `y` in a card `inner_w` wide inside: one line of the grid, or the control under the label
/// when the label is longer than the column or the control, its text whole, does not fit beside it.
fn layout_row(p: &mut Painter, r: &RowSpec, cols: Columns, x: f32, y: f32, inner_w: f32) -> RowLay {
    let indent = if r.child { CHILD_INDENT } else { 0.0 };
    let (x, w) = (x + indent, (inner_w - indent).max(0.0));
    let lead_w = if r.mute.is_some() || (cols.lead && matches!(r.ctl, Ctl::Slider { .. })) {
        LEAD_W
    } else {
        0.0
    };
    let gear_w = if r.gear.is_some() { GEAR_W } else { 0.0 };
    let ctl = ctl_cell(p, &r.ctl);
    // The card's column, or (a row drawn alone) the label's own width up to its share.
    let want = label_w(p, r) + LABEL_GAP;
    let label_col = if r.label.is_empty() {
        0.0
    } else if cols.label > 0.0 {
        cols.label
    } else {
        want.min(label_cap(w))
    };
    let line = Flex::row().align(Align::Center);
    let cells = [
        Cell::fixed(label_col),
        Cell::fixed(lead_w),
        ctl,
        Cell::fixed(gear_w),
    ];
    // What the line needs with the control as narrow as it may be there.
    let least = label_col + lead_w + beside_w(p, &r.ctl) + gear_w;
    if r.label.is_empty() || (least <= w && want <= label_col) {
        let rects = line.layout(Rect::new(x, y, w, ROW_H), &cells);
        return RowLay {
            h: ROW_H,
            label: rects[0],
            room: (rects[0].w - LABEL_GAP).max(0.0),
            lead: rects[1],
            ctl: rects[2],
            gear: rects[3],
        };
    }
    // Too narrow: the label on a line of its own, the control under it.
    let h = STACK_HEAD + CTL_H + STACK_FOOT;
    let lines = Flex::column().layout(
        Rect::new(x, y, w, h),
        &[Cell::fixed(STACK_HEAD), Cell::fixed(CTL_H)],
    );
    let under = line.layout(lines[1], &[Cell::fixed(lead_w), ctl, Cell::fixed(gear_w)]);
    RowLay {
        h,
        label: lines[0],
        room: lines[0].w,
        lead: under[0],
        ctl: under[1],
        gear: under[2],
    }
}

/// The cells of an [`Item::Inline`]: each entry is its label and its control.
fn inline_cells(p: &mut Painter, parts: &[Inline]) -> Vec<Cell> {
    parts
        .iter()
        .map(|e| {
            let lw = if e.label.is_empty() {
                0.0
            } else {
                p.measure(Face::Ui, SIZE_LABEL, &e.label).ceil() + INLINE_LABEL_GAP
            };
            Cell::fixed(lw + ctl_cell(p, &e.ctl).natural()).cross(CTL_H)
        })
        .collect()
}

fn inline_flex() -> Flex {
    Flex::row()
        .wrap(true)
        .gap(INLINE_GAP)
        .line_gap(INLINE_LINE_GAP)
        .padding(mdshared_ui::layout::Insets::xy(0.0, (ROW_H - CTL_H) / 2.0))
}

/// The height `items` take in a card `inner_w` wide inside.
pub fn items_height(p: &mut Painter, items: &[Item], inner_w: f32) -> f32 {
    let grids = Grids::of(p, items, inner_w);
    items
        .iter()
        .map(|it| match it {
            Item::Row(r) => layout_row(p, r, grids.for_row(r), 0.0, 0.0, inner_w).h,
            Item::Sub(..) => SUB_H,
            Item::Note(t) => note_height(p, t, inner_w),
            Item::Inline(parts) => {
                let cells = inline_cells(p, parts);
                inline_flex().cross_extent(inner_w, &cells)
            }
        })
        .sum()
}

fn note_height(p: &mut Painter, text: &str, w: f32) -> f32 {
    widgets::note_h(p, text, w) + 10.0
}

/// Draws a control into `r` (left aligned, centred on its height) and records its region.
fn draw_ctl(
    p: &mut Painter,
    env: &mut Env,
    pal: &Palette,
    name: &str,
    help: &str,
    ctl: &Ctl,
    r: Rect,
) {
    let from = env.hits.len();
    let place = |w: f32, h: f32| Rect::new(r.x, r.cy() - h / 2.0, w.min(r.w), h);
    match ctl {
        Ctl::Toggle(on, bind) => {
            let b = place(TOGGLE_W, TOGGLE_H);
            let hit = env.toggle_hit(*on, *bind);
            widgets::switch(p, env, pal, b, *on, hit);
            env.hits.add(hit, b);
            env.hits
                .describe(|| (name.to_owned(), AccessKind::Switch(*on)));
        }
        Ctl::Seg {
            labels,
            sel,
            live,
            bind,
        } => {
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let seg_r = place(widgets::segments_w(p, &refs), SEG_H);
            let gate = env.gate(*bind);
            let hits: Vec<Hit> = match (live, gate) {
                (Some(mk), _) => (0..labels.len()).map(mk).collect(),
                (None, Ok(_)) => (0..labels.len()).map(|k| seg_hit(env, *bind, k)).collect(),
                (None, Err(_)) => Vec::new(),
            };
            let rects = widgets::segmented(p, env, pal, seg_r, &refs, *sel, &hits);
            match gate {
                Err(why) if live.is_none() => {
                    env.hits.add(Hit::Inert(why), seg_r);
                    env.hits.describe_choices(name, labels, *sel, &rects);
                }
                // Steps to take, not a value to be at: each segment is pressed on its own, in one row.
                Ok(s) if s.is_step() => {
                    let (g, row) = (env.hits.begin_group(), env.hits.pick_rows(s));
                    for (k, (h, rc)) in hits.into_iter().zip(&rects).enumerate() {
                        let focus = Focus::Pick(s, row, k as u8);
                        if env.on(focus) {
                            widgets::ring_inside(p, env, *rc);
                        }
                        env.hits.add_in_group(g, focus, false, h, *rc);
                        env.hits
                            .describe(|| (format!("{name}: {}", labels[k]), AccessKind::Button));
                    }
                }
                _ => {
                    env.hits.add_choice(&hits, &rects, seg_r);
                    env.hits.describe_segments(hits.len(), |i| {
                        (
                            format!("{name}: {}", labels[i]),
                            AccessKind::Choice(*sel == Some(i)),
                        )
                    });
                }
            }
        }
        Ctl::Slider {
            frac,
            reading,
            from_middle,
            bind,
        } => {
            let rw = widgets::reading_w(p, reading);
            let cells = Flex::row().gap(READING_GAP).layout(
                Rect::new(r.x, r.cy() - CTL_H / 2.0, r.w, CTL_H),
                &[Cell::flex(1.0).min(40.0), Cell::fixed(rw)],
            );
            let (track, read) = (cells[0], cells[1]);
            let hit = env.slide_hit(*bind, frac.is_some(), Hit::Slide);
            let kind = if *from_middle {
                SliderKind::FLAT.bipolar()
            } else {
                SliderKind::FLAT
            };
            widgets::slide(p, env, pal, track, *frac, kind, hit);
            p.text_right(
                Face::Ui,
                SIZE_VALUE,
                read.right(),
                read.cy(),
                reading,
                pal.muted,
            );
            // A live slider is taken by its track; a read-only one says why over its reading too.
            let area = if matches!(hit, Hit::Slide(_)) {
                track
            } else {
                Rect::new(r.x, track.y, r.w, track.h)
            };
            env.hits.add(hit, area);
            env.hits.describe(|| {
                let text = match bind {
                    Bind::Live(s) => s.current(env.model).map(|v| s.text(v)),
                    Bind::Off(_) => None,
                };
                (
                    name.to_owned(),
                    AccessKind::Slider(text.unwrap_or_else(|| reading.clone())),
                )
            });
        }
        Ctl::Dropdown {
            text,
            options,
            bind,
        } => {
            let b = place(dropdown_want(p, text, options), CTL_H);
            let hit = env.open_hit(*bind);
            widgets::dropdown(p, env, pal, b, text, hit);
            env.hits.add(hit, b);
            env.hits
                .describe(|| (name.to_owned(), AccessKind::Popup(text.clone())));
            // A name the field has no room for is whole in its tip (one out of use says why instead).
            if hit.acts() && widgets::dropdown_w(p, text) > b.w + 0.5 {
                env.hits.add_tip(b, text.as_str());
            }
        }
        Ctl::Colour { rgb, hex, bind } => {
            let hex_w = p.measure(Face::Mono, SIZE_VALUE, hex).ceil();
            let b = place(SWATCH_W + SWATCH_GAP + hex_w, CTL_H);
            let hit = env.open_hit(*bind);
            let sw = Rect::new(b.x, b.cy() - SWATCH_H / 2.0, SWATCH_W, SWATCH_H);
            let edge = if env.over(hit, b) || env.is_pressed(hit) {
                pal.accent
            } else {
                pal.line
            };
            if env.focused(hit) {
                draw_ring(p, &env.pal, b, 5.0);
            }
            p.frame(sw, 5.0, pal.field, edge);
            if let Some(c) = rgb {
                p.rbox(sw.inset(1.0), 4.0, *c);
            }
            p.text(
                Face::Mono,
                SIZE_VALUE,
                sw.right() + SWATCH_GAP,
                b.cy(),
                hex,
                if rgb.is_some() { pal.text } else { pal.muted },
                hex_w + 1.0,
            );
            env.hits.add(hit, b);
            env.hits
                .describe(|| (name.to_owned(), AccessKind::Popup(hex.clone())));
        }
        Ctl::Swatches { colours, bind } => {
            let b = place(swatches_w(colours.len()), CTL_H);
            let squares = Flex::row()
                .gap(PICK_GAP)
                .align(Align::Center)
                .layout(b, &vec![Cell::fixed(PICK).cross(PICK); colours.len()]);
            // One row for Tab, entered at the colour that is set.
            let gate = env.gate(*bind);
            let g = env.hits.begin_group();
            let row = gate.map_or(0, |s| env.hits.pick_rows(s));
            for (k, (c, sq)) in colours.iter().zip(squares).enumerate() {
                let describe = || {
                    let mut label = format!("{name}: {}", crate::intent::hex_of(*c));
                    let duplicates = colours[..k].iter().filter(|rgb| *rgb == c).count();
                    if duplicates > 0 {
                        label.push_str(&format!(" ({})", duplicates + 1));
                    }
                    (label, AccessKind::Choice(env.model.colour == Some(*c)))
                };
                let s = match gate {
                    Ok(s) => s,
                    Err(why) => {
                        p.rbox(sq, 4.0, *c);
                        env.hits.add(Hit::Inert(why), sq);
                        env.hits.describe(describe);
                        continue;
                    }
                };
                let v = crate::intent::rgb_val(*c);
                let (hit, focus) = (Hit::Set(s, v), Focus::Pick(s, row, k as u8));
                if env.on(focus) {
                    draw_ring(p, &env.pal, sq, 4.0);
                }
                if env.over(hit, sq) {
                    p.rbox(sq.inset(-2.0), 5.0, pal.accent);
                }
                p.rbox(sq, 4.0, *c);
                let lead = s.current(env.model) == Some(v);
                env.hits.add_in_group(g, focus, lead, hit, sq);
                env.hits.describe(describe);
            }
        }
        Ctl::Value { text, mono } => {
            let face = if *mono { Face::Mono } else { Face::Ui };
            p.text(face, SIZE_VALUE, r.x, r.cy(), text, pal.muted, r.w);
            env.hits.access_text(r, || format!("{name}: {text}"));
            if p.measure(face, SIZE_VALUE, text) > r.w + 0.5 {
                tip_label(env, r, text);
            }
        }
        Ctl::Button { label, hit } => {
            let b = place(widgets::button_w(p, label), CTL_H);
            let live = env.pal;
            widgets::button(p, env, &live, b, label, Kind::Secondary, *hit);
            env.hits.add(*hit, b);
            env.hits.describe(|| {
                let name = match hit {
                    Hit::Run(Job::ApplyLighting(i) | Job::DeleteLighting(i)) => env
                        .model
                        .saved
                        .profiles
                        .iter()
                        .find(|p| super::hit::Saved::of(&p.name) == *i)
                        .map_or_else(|| label.clone(), |p| format!("{label} {}", p.name)),
                    _ if name.is_empty() => label.clone(),
                    _ => format!("{name}: {label}"),
                };
                (name, AccessKind::Button)
            });
        }
    }
    env.hits.access_help_from(from, help);
}

/// An endpoint's gear: a click shows or hides its Windows settings under the row.
fn draw_gear(p: &mut Painter, env: &mut Env, cell: Rect, name: &str, i: u8, open: bool) {
    let pal = env.pal;
    let hit = Hit::Gear(i);
    let r = Rect::new(
        cell.right() - ICON_BTN,
        cell.cy() - ICON_BTN / 2.0,
        ICON_BTN,
        ICON_BTN,
    );
    widgets::icon_button(p, env, &pal, r, crate::icons::GEAR, open, hit);
    env.hits.add(hit, r);
    env.hits
        .describe(|| (format!("{name} settings"), AccessKind::Expander(open)));
    env.hits.add_tip(
        r,
        if open {
            Os::says(
                "Hide this endpoint's Windows settings.",
                "Hide this endpoint's macOS settings.",
                "Hide this endpoint's system settings.",
            )
        } else {
            Os::says(
                "Audio Quality, balance and default device (Windows).",
                "Audio Quality, balance and default device (macOS).",
                "Audio Quality, balance and default device.",
            )
        },
    );
}

/// A mute as a speaker icon (crossed out while muted); a click asks for the other state.
fn draw_mute(
    p: &mut Painter,
    env: &mut Env,
    cell: Rect,
    name: &str,
    muted: Option<bool>,
    bind: Bind,
) {
    let pal = env.pal;
    let hit = env.toggle_hit(muted, bind);
    let r = Rect::new(cell.x, cell.cy() - ICON_BTN / 2.0, ICON_BTN, ICON_BTN);
    let icon = if muted == Some(true) {
        mdshared_ui::glyph::MUTED
    } else {
        mdshared_ui::glyph::SPEAKER
    };
    widgets::icon_button(p, env, &pal, r, icon, false, hit);
    env.hits.add(hit, r);
    env.hits
        .describe(|| (format!("{name} mute"), AccessKind::Switch(muted)));
    env.hits.add_tip(
        r,
        if muted == Some(true) {
            "Muted: click to unmute."
        } else {
            "Click to mute."
        },
    );
}

/// A label's region: nothing to click, it only carries the tip.
fn tip_label(env: &mut Env, r: Rect, help: &str) {
    if !help.is_empty() {
        env.hits.add(Hit::Label, r);
        env.hits.add_tip(r, help);
    }
}

/// Draws `items` from `area`'s top (its height is not used) in the palette `pal` (the card's, dimmed when the card
/// is out of use). Returns the height drawn.
pub fn draw_items(
    p: &mut Painter,
    env: &mut Env,
    pal: &Palette,
    items: &[Item],
    area: Rect,
) -> f32 {
    let grids = Grids::of(p, items, area.w);
    let full = env.pal;
    let mut y = area.y;
    for it in items {
        match it {
            Item::Row(r) => {
                let pal = if r.own { &full } else { pal };
                let lay = layout_row(p, r, grids.for_row(r), area.x, y, area.w);
                if r.child {
                    widgets::vline(p, pal, area.x + 5.0, y + 4.0, lay.h - 8.0);
                }
                if !r.label.is_empty() {
                    let cy = lay.label.cy();
                    let badge_w = r
                        .badge
                        .as_ref()
                        .map_or(0.0, |(t, _)| widgets::badge_w(p, t) + 8.0);
                    let room = (lay.room - badge_w).max(0.0);
                    let used = p.text(
                        Face::Ui,
                        SIZE_LABEL,
                        lay.label.x,
                        cy,
                        &r.label,
                        pal.text,
                        room,
                    );
                    if let Some((t, tone)) = &r.badge {
                        let x = lay.label.x + used + 8.0;
                        let w = widgets::badge(p, pal, x, cy, t, *tone);
                        env.hits.access_text(Rect::new(x, cy - 10.0, w, 20.0), || {
                            format!("{}: {t}", r.label)
                        });
                    }
                    let lr = Rect::new(lay.label.x, cy - 10.0, used.max(1.0), 20.0);
                    tip_label(env, lr, &r.help);
                }
                if let Some((muted, bind)) = r.mute {
                    draw_mute(p, env, lay.lead, &r.label, muted, bind);
                }
                let from = env.hits.len();
                draw_ctl(p, env, pal, &r.label, &r.help, &r.ctl, lay.ctl);
                // A switch says what it switches by its row's tip too (the label can sit a column away).
                if matches!(r.ctl, Ctl::Toggle(..))
                    && !r.help.is_empty()
                    && let Some((hit, cr)) = env.hits.last_from(from)
                    && hit.acts()
                {
                    env.hits.add_tip(cr, r.help.as_str());
                }
                if let Some((i, open)) = r.gear {
                    draw_gear(p, env, lay.gear, &r.label, i, open);
                }
                y += lay.h;
            }
            Item::Sub(title, help) => {
                widgets::hline(p, pal, area.x, y + 10.0, area.w);
                let used = p.text(
                    Face::Semibold,
                    SIZE_CAPTION,
                    area.x,
                    y + 25.0,
                    title,
                    pal.muted,
                    area.w,
                );
                let label = Rect::new(area.x, y + 15.0, used.max(1.0), 20.0);
                tip_label(env, label, help);
                env.hits.access_text(label, || title.clone());
                y += SUB_H;
            }
            Item::Inline(parts) => {
                let cells = inline_cells(p, parts);
                let flex = inline_flex();
                let h = flex.cross_extent(area.w, &cells);
                let rects = flex.layout(Rect::new(area.x, y, area.w, h), &cells);
                for (e, cell) in parts.iter().zip(rects) {
                    let mut x = cell.x;
                    if !e.label.is_empty() {
                        let lw = p.measure(Face::Ui, SIZE_LABEL, &e.label).ceil();
                        p.text(
                            Face::Ui,
                            SIZE_LABEL,
                            x,
                            cell.cy(),
                            &e.label,
                            pal.text,
                            lw + 1.0,
                        );
                        tip_label(env, Rect::new(x, cell.cy() - 10.0, lw, 20.0), &e.help);
                        x += lw + INLINE_LABEL_GAP;
                    }
                    let c = Rect::new(x, cell.y, cell.right() - x, cell.h);
                    let from = env.hits.len();
                    draw_ctl(p, env, pal, &e.label, &e.help, &e.ctl, c);
                    // The control says the same as its label, where it has nothing of its own to say.
                    if !e.help.is_empty()
                        && let Some((hit, cr)) = env.hits.last_from(from)
                        && hit.acts()
                    {
                        env.hits.add_tip(cr, e.help.as_str());
                    }
                }
                y += h;
            }
            Item::Note(t) => {
                widgets::note(p, pal, area.x, y + 2.0, area.w, t);
                let height = note_height(p, t, area.w);
                env.hits
                    .access_text(Rect::new(area.x, y + 2.0, area.w, height), || t.clone());
                y += height;
            }
        }
    }
    y - area.y
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::Setting;
    use mdshared_text::Bitmap;
    use mdshared_ui::gfx::Gfx;

    fn with_painter<T>(f: impl FnOnce(&mut Painter) -> T) -> T {
        let (mut bmp, mut gfx) = (Bitmap::new(8, 8), Gfx::new());
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        f(&mut p)
    }

    fn speakers() -> RowSpec {
        row(
            "Speakers",
            seg(
                &["Stereo", "5.1", "7.1"],
                None,
                Bind::Off(Why::SpeakerSetup),
            ),
        )
    }

    fn lay(p: &mut Painter, items: &[Item], i: usize, w: f32) -> RowLay {
        let Item::Row(r) = &items[i] else {
            panic!("a row")
        };
        let grids = Grids::of(p, items, w);
        layout_row(p, r, grids.for_row(r), 0.0, 0.0, w)
    }

    #[test]
    fn the_controls_of_a_card_start_on_one_line_right_after_its_longest_label() {
        with_painter(|p| {
            let items = vec![
                row(
                    "Output",
                    seg(
                        &["Speakers", "Headphones"],
                        Some(0),
                        Bind::Off(Why::NoWrite),
                    ),
                )
                .item(),
                speakers().item(),
                row(
                    "Headphones",
                    Ctl::Toggle(Some(true), Bind::Off(Why::NoWrite)),
                )
                .item(),
            ];
            let rows: Vec<RowLay> = (0..3).map(|i| lay(p, &items, i, 800.0)).collect();
            assert!(
                rows.iter()
                    .all(|r| r.h == ROW_H && r.ctl.x == rows[0].ctl.x)
            );
            let longest = p.measure(Face::Ui, SIZE_LABEL, "Headphones").ceil();
            assert_eq!(
                rows[0].ctl.x,
                longest + LABEL_GAP,
                "the column is the longest label and a gap"
            );
        });
    }

    #[test]
    fn every_control_of_a_card_starts_on_one_column_up_to_its_share() {
        with_painter(|p| {
            let long = "Headphone virtualization to Line Out";
            let items = vec![
                row("Filters", dd("Fast", &[], Bind::Live(Setting::DacFilter))).item(),
                row(long, Ctl::Toggle(Some(false), Bind::Off(Why::NoWrite))).item(),
            ];
            let longest = p.measure(Face::Ui, SIZE_LABEL, long).ceil() + LABEL_GAP;
            // Room for the longest label: the column is it, for both rows.
            let (short, own) = (lay(p, &items, 0, 600.0), lay(p, &items, 1, 600.0));
            assert_eq!(short.ctl.x, longest);
            assert_eq!(own.ctl.x, longest);
            // A narrow card: no room for the long label beside its switch, so it is whole on a line of its own, and
            // the short label's column leaves the dropdown its room.
            let (short, own) = (lay(p, &items, 0, 200.0), lay(p, &items, 1, 200.0));
            assert!(own.h > ROW_H && own.ctl.y > own.label.y && own.ctl.x == 0.0);
            assert_eq!(own.room, 200.0);
            assert!(short.h == ROW_H && short.ctl.x <= label_cap(200.0));
            assert!(short.ctl.right() <= 200.0 + 0.5, "{short:?}");
            // A card of switches gives its labels the room: the long label fits at 300.
            let switches = vec![
                row("Filters", Ctl::Toggle(Some(true), Bind::Off(Why::NoWrite))).item(),
                row(long, Ctl::Toggle(Some(false), Bind::Off(Why::NoWrite))).item(),
            ];
            assert_eq!(lay(p, &switches, 0, 300.0).ctl.x, longest);
        });
    }

    #[test]
    fn the_rows_set_in_under_a_row_are_a_grid_of_their_own() {
        with_painter(|p| {
            let main = vec![row("Volume", Ctl::Toggle(Some(true), Bind::Off(Why::NoWrite))).item()];
            let mut open = main.clone();
            open.push(
                row(
                    "Set as Default Device",
                    Ctl::Toggle(Some(true), Bind::Off(Why::NoWrite)),
                )
                .child()
                .item(),
            );
            // Opening the settings under the row does not move the row's control.
            assert_eq!(lay(p, &main, 0, 800.0), lay(p, &open, 0, 800.0));
            assert!(lay(p, &open, 1, 800.0).label.x == CHILD_INDENT);
        });
    }

    /// The settings behind a gear under short names ("Line In"): each label is whole at every width a card has, beside
    /// its control where there is room.
    #[test]
    fn no_label_is_cut_short() {
        with_painter(|p| {
            let off = Bind::Off(Why::NoWrite);
            let slider = Ctl::Slider {
                frac: Some(0.5),
                reading: "68".into(),
                from_middle: false,
                bind: off,
            };
            let items = vec![
                row("Line In", slider.clone())
                    .mute(Some(false), off)
                    .gear(1, true)
                    .item(),
                row("Audio Quality", dd("2 channel, 24 bit, 48 kHz", &[], off))
                    .child()
                    .item(),
                row("Balance", slider).child().item(),
                row("Set as Default Device", Ctl::Toggle(Some(true), off))
                    .child()
                    .item(),
                row(
                    "Set as Default Communication Device",
                    Ctl::Toggle(Some(false), off),
                )
                .child()
                .item(),
                row("Speakers", Ctl::Toggle(Some(false), off))
                    .badge("In use", Tone::Quiet)
                    .item(),
            ];
            for w in (240..=900).step_by(20).map(|w| w as f32) {
                for (i, item) in items.iter().enumerate() {
                    let Item::Row(r) = item else { unreachable!() };
                    let (at, want) = (lay(p, &items, i, w), label_w(p, r));
                    let line = w - if r.child { CHILD_INDENT } else { 0.0 };
                    assert!(at.room >= want.min(line), "{} at {w}: {at:?}", r.label);
                    assert!(at.ctl.right() <= w + 0.5, "{} at {w}: {at:?}", r.label);
                }
            }
            // With room, the panel's controls are one column beside their labels.
            let wide: Vec<RowLay> = (1..5).map(|i| lay(p, &items, i, 800.0)).collect();
            assert!(
                wide.iter()
                    .all(|r| r.h == ROW_H && r.ctl.x == wide[0].ctl.x)
            );
        });
    }

    #[test]
    fn every_slider_of_a_grid_keeps_the_mutes_room_when_one_row_has_a_mute() {
        with_painter(|p| {
            let slider = |label: &str| {
                row(
                    label,
                    Ctl::Slider {
                        frac: Some(0.5),
                        reading: "50".into(),
                        from_middle: false,
                        bind: Bind::Off(Why::NoWrite),
                    },
                )
            };
            let items = vec![
                slider("Line In")
                    .mute(Some(false), Bind::Off(Why::NoWrite))
                    .item(),
                slider("Mic").item(),
            ];
            let (a, b) = (lay(p, &items, 0, 800.0), lay(p, &items, 1, 800.0));
            assert_eq!(a.lead.w, LEAD_W);
            assert_eq!(a.ctl.x, b.ctl.x, "the sliders start together");
        });
    }

    #[test]
    fn a_control_that_does_not_fit_beside_its_label_goes_under_it() {
        with_painter(|p| {
            let items = vec![speakers().item()];
            let wide = lay(p, &items, 0, 400.0);
            assert_eq!(wide.h, ROW_H);
            let narrow = lay(p, &items, 0, 180.0);
            assert!(narrow.h > ROW_H && narrow.ctl.y > narrow.label.y);
            assert_eq!(items_height(p, &items, 180.0), narrow.h);
            // A dropdown goes under its label before its text is cut short.
            let d = vec![
                row(
                    "DAC filter",
                    dd(
                        "Slow Roll-off / Minimum Phase",
                        &[],
                        Bind::Live(Setting::DacFilter),
                    ),
                )
                .item(),
            ];
            let whole = widgets::dropdown_w(p, "Slow Roll-off / Minimum Phase");
            assert_eq!(lay(p, &d, 0, 600.0).h, ROW_H);
            let under = lay(p, &d, 0, whole + 10.0);
            assert!(under.h > ROW_H && under.ctl.w == whole, "{under:?}");
            // A card with less room than that squeezes it.
            let squeezed = lay(p, &d, 0, 170.0);
            assert!(squeezed.h > ROW_H && squeezed.ctl.right() <= 170.5);
        });
    }

    /// Profiles in two columns: "Slow Roll-off / Minimum Phase" was cut beside the longest label of the card.
    #[test]
    fn a_value_is_whole_beside_its_label_or_under_it() {
        with_painter(|p| {
            let text = "Slow Roll-off / Minimum Phase";
            let items = vec![
                row("DAC filter", value(text)).item(),
                row("Read the status again", value("Off")).item(),
            ];
            let whole = p.measure(Face::Ui, SIZE_VALUE, text);
            for w in (200..=600).step_by(10).map(|w| w as f32) {
                let at = lay(p, &items, 0, w);
                assert!(at.ctl.w >= whole.min(w), "{w}: {at:?}");
                assert!(at.ctl.right() <= w + 0.5, "{w}: {at:?}");
            }
        });
    }

    /// "Custom" in a field sized for the longest preset: it stays inside its card at every width.
    #[test]
    fn a_dropdown_with_a_short_text_and_long_options_stays_in_its_card() {
        with_painter(|p| {
            let items = vec![
                row(
                    "Acoustic echo cancellation",
                    Ctl::Toggle(Some(true), Bind::Off(Why::NoWrite)),
                )
                .item(),
                row(
                    "Mic EQ preset",
                    dd(
                        "Custom",
                        &["Preset 10 - Reduce harshness, improve"],
                        Bind::Live(Setting::MicEqPreset),
                    ),
                )
                .child()
                .item(),
            ];
            for w in (200..=600).step_by(5).map(|w| w as f32) {
                let at = lay(p, &items, 1, w);
                assert!(at.ctl.right() <= w + 0.5, "{w}: {at:?}");
            }
        });
    }

    #[test]
    fn a_dropdown_too_narrow_for_its_text_has_it_in_its_tip() {
        with_painter(|p| {
            let m = crate::sample::Sample::Busy.model();
            let mut anim = mdshared_ui::anim::Animator::new();
            let long = "Preset 3 - Reduce harshness, improve vocal";
            let pal = mdshared_ui::theme::DARK;
            for (w, name, tip) in [(200.0, long, Some(long)), (900.0, "Preset 4", None)] {
                let preset = dd(name, &[], Bind::Live(Setting::MicEqPreset));
                let items = [row("Mic EQ preset", preset).item()];
                let mut env = Env::new(pal, &m, None, None, &mut anim);
                draw_items(p, &mut env, &pal, &items, Rect::new(0.0, 0.0, w, 0.0));
                let r = env
                    .hits
                    .rect_of(Hit::Open(Setting::MicEqPreset))
                    .expect("a field");
                let at = env.hits.tip_at(r.cx(), r.cy()).map(|(_, t)| t);
                assert_eq!(at, tip, "{w}");
            }
        });
    }

    /// A row with a switch of its own looks on a faint card as it does on any other.
    #[test]
    fn a_row_of_its_own_is_drawn_in_full_on_a_faint_card() {
        let m = crate::sample::Sample::Busy.model();
        let full = mdshared_ui::theme::DARK;
        let faint = widgets::dimmed(&full, full.popup);
        let draw = |pal: &Palette, own: bool| {
            let (mut bmp, mut gfx) = (Bitmap::new(300, 40), Gfx::new());
            let mut anim = mdshared_ui::anim::Animator::new();
            let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
            let mut env = Env::new(full, &m, None, None, &mut anim);
            let mut r = row(
                "Ring",
                Ctl::Toggle(Some(true), Bind::Live(Setting::VolumeRing)),
            );
            r.own = own;
            let area = Rect::new(0.0, 0.0, 300.0, 0.0);
            draw_items(&mut p, &mut env, pal, &[r.item()], area);
            drop(p);
            bmp.pixels
        };
        assert!(draw(&faint, true) == draw(&full, false));
        assert!(draw(&faint, false) != draw(&full, false));
    }

    #[test]
    fn inline_controls_wrap_onto_more_lines_when_the_card_is_narrow() {
        with_painter(|p| {
            let items = vec![Item::Inline(vec![
                Inline::new(
                    "Direct Mode",
                    Ctl::Toggle(Some(false), Bind::Off(Why::NoWrite)),
                ),
                Inline::new(
                    "SPDIF-Out Direct Mode",
                    Ctl::Toggle(Some(false), Bind::Off(Why::NoWrite)),
                ),
            ])];
            let one = items_height(p, &items, 600.0);
            let two = items_height(p, &items, 200.0);
            assert_eq!(one, ROW_H);
            assert_eq!(two, ROW_H + INLINE_LINE_GAP + CTL_H);
        });
    }
}
