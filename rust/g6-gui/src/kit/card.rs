//! Cards: a titled tile of rows and drawn parts, and the grid the cards of a page flow in.
//!
//! A page is a list of [`Card`]s. Plain cards share the width in columns at least [`COL_MIN`] wide; a card that
//! `span`s takes a line of its own; mixer groups ([`Rack`]) keep the width of their strips and wrap like words. The
//! placing is the toolkit's `layout::Flex` with wrapping, and a card's ground is the toolkit's tile.

use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::layout::{Align, Flex, Insets, Item as Cell};

use super::env::Env;
use super::hit::{Bind, Why};
use super::metrics::*;
use super::row::{Item, draw_items, items_height};
use super::widgets::{self, dimmed};

type DrawFn<'a> = Box<dyn Fn(&mut Painter, &mut Env, Rect) + 'a>;

/// A piece of a card's body that is not rows: a curve, a row of dials, a rack of strips. `h` is its height.
pub struct Draw<'a> {
    pub h: f32,
    pub f: DrawFn<'a>,
}

pub enum Part<'a> {
    Items(Vec<Item>),
    Draw(Draw<'a>),
}

/// A mixer group: a card that is as wide as its strips, with a small capital title.
pub struct Rack {
    /// The names of the strips; the card is wide enough for the widest on one line.
    pub names: Vec<String>,
    /// A wide strip (the playback master) is at least [`MASTER_STRIP_W`].
    pub master: bool,
}

pub struct Card<'a> {
    pub title: String,
    /// A switch in the header.
    pub head: Option<Option<bool>>,
    /// What the header's switch writes.
    pub head_bind: Bind,
    /// What is written before the header's switch ("Mute mix").
    pub head_label: Option<String>,
    pub parts: Vec<Part<'a>>,
    /// Takes the whole row of the grid.
    pub span: bool,
    /// The whole card is out of use (its effect is bypassed): drawn fainter.
    pub off: bool,
    pub rack: Option<Rack>,
}

impl<'a> Card<'a> {
    pub fn new(title: &str, items: Vec<Item>) -> Card<'a> {
        Card {
            title: title.into(),
            head: None,
            head_bind: Bind::Off(Why::NoWrite),
            head_label: None,
            parts: vec![Part::Items(items)],
            span: false,
            off: false,
            rack: None,
        }
    }
    pub fn head(mut self, on: Option<bool>, bind: Bind) -> Card<'a> {
        self.head = Some(on);
        self.head_bind = bind;
        self
    }
    pub fn head_label(mut self, label: &str) -> Card<'a> {
        self.head_label = Some(label.into());
        self
    }
    pub fn span(mut self) -> Card<'a> {
        self.span = true;
        self
    }
    pub fn off(mut self, off: bool) -> Card<'a> {
        self.off = off;
        self
    }
    pub fn rack(mut self, names: Vec<String>, master: bool) -> Card<'a> {
        self.rack = Some(Rack { names, master });
        self
    }
    pub fn then(mut self, part: Part<'a>) -> Card<'a> {
        self.parts.push(part);
        self
    }

    fn bare(&self) -> bool {
        self.title.is_empty() && self.head.is_none() && self.rack.is_none()
    }

    /// The title as the header writes it, and the size it is written at.
    fn heading(&self) -> (String, f32) {
        if self.rack.is_some() {
            (self.title.to_uppercase(), SIZE_CAPTION)
        } else {
            (self.title.clone(), SIZE_CARD)
        }
    }

    /// The header's cells after the title: the label before the switch, and the switch.
    fn head_cells(&self, p: &mut Painter) -> [Cell; 2] {
        let label = self.head_label.as_ref().map_or(0.0, |l| {
            p.measure(Face::Semibold, SIZE_CAPTION, l).ceil() + 8.0
        });
        let switch = if self.head.is_some() { TOGGLE_W } else { 0.0 };
        [Cell::fixed(label), Cell::fixed(switch).cross(TOGGLE_H)]
    }
}

/// The width of each strip of a rack: at least [`STRIP_W`] ([`MASTER_STRIP_W`] for the master), and wide enough
/// for the widest name on one line.
pub fn strip_w(p: &mut Painter, names: &[String], master: bool) -> f32 {
    let widest = names
        .iter()
        .map(|n| p.measure(Face::Ui, SIZE_SMALL, n))
        .fold(0.0_f32, f32::max);
    // A strip without a level says so under its fader, on one line.
    let least = (if master { MASTER_STRIP_W } else { STRIP_W }).max(no_meter_w(p));
    (widest + 10.0).ceil().max(least)
}

/// The width of what a strip without a level says, with 6 px of air.
fn no_meter_w(p: &mut Painter) -> f32 {
    (p.measure(Face::Ui, SIZE_SMALL, crate::levels::NO_METER) + 6.0).ceil()
}

/// What each strip of a rack `room` wide gets: all as wide as the widest name needs when that fits, else each as wide
/// as its own name needs (and at least [`STRIP_W`], [`MASTER_STRIP_W`] for the master), so a short name gives up
/// the room a long one's strip has.
pub fn strip_widths(p: &mut Painter, names: &[String], master: bool, room: f32) -> Vec<f32> {
    let uniform = strip_w(p, names, master);
    if uniform * names.len() as f32 <= room + 0.5 {
        return vec![uniform; names.len()];
    }
    let mut w = compact_widths(p, names, master);
    // Not even those fit (a very narrow window): every strip gives up its share, so none leaves its card.
    let sum: f32 = w.iter().sum();
    if sum > room && sum > 0.0 {
        w.iter_mut().for_each(|x| *x *= (room / sum).max(0.0));
    }
    w
}

fn compact_widths(p: &mut Painter, names: &[String], master: bool) -> Vec<f32> {
    // The same least width as `strip_w`, "no meter" included.
    let least = (if master { MASTER_STRIP_W } else { STRIP_W }).max(no_meter_w(p));
    names
        .iter()
        .map(|n| {
            (p.measure(Face::Ui, SIZE_SMALL, n) + 10.0)
                .ceil()
                .max(least)
        })
        .collect()
}

/// The width a rack wants: its strips, or its header when that is wider. `compact`: each strip as wide as its own name.
fn rack_w(p: &mut Painter, card: &Card, rack: &Rack, compact: bool) -> f32 {
    let strips = if compact {
        compact_widths(p, &rack.names, rack.master).iter().sum()
    } else {
        strip_w(p, &rack.names, rack.master) * rack.names.len() as f32
    } + 8.0;
    let (title, size) = card.heading();
    let cells = card.head_cells(p);
    let head = 2.0 * RACK_PAD
        + p.measure(Face::Semibold, size, &title).ceil()
        + cells.iter().map(Cell::natural).sum::<f32>()
        + 8.0;
    strips.max(head).ceil()
}

#[cfg(test)]
/// The width a mixer group wants (0 for another card): its strips as wide as the widest name, or `compact`: each as
/// wide as its own.
pub fn rack_width(p: &mut Painter, card: &Card, compact: bool) -> f32 {
    card.rack
        .as_ref()
        .map_or(0.0, |r| rack_w(p, card, r, compact))
}

/// A mixer group's height when its page has `avail` px of view left for `lines` lines of groups: as high as it
/// can be up to [`RACK_H`] so that they all fit, but not lower than [`RACK_MIN_H`] (then the page scrolls).
pub fn rack_h(avail: f32, lines: usize) -> f32 {
    let lines = lines.max(1) as f32;
    ((avail - (lines - 1.0) * GRID_GAP) / lines).clamp(RACK_MIN_H, RACK_H)
}

fn card_height(p: &mut Painter, card: &Card, w: f32, rack_h: f32) -> f32 {
    if card.rack.is_some() {
        return rack_h;
    }
    let inner = w - 2.0 * CARD_PAD;
    let top = if card.bare() {
        BARE_TOP
    } else {
        CARD_HEAD + CARD_HEAD_GAP
    };
    top + card
        .parts
        .iter()
        .map(|part| match part {
            Part::Items(items) => items_height(p, items, inner),
            Part::Draw(d) => d.h,
        })
        .sum::<f32>()
        + CARD_FOOT
}

/// Draws one card at `r`.
fn draw_card(p: &mut Painter, env: &mut Env, card: &Card, r: Rect) {
    env.hits.access_card(&card.title, r);
    let pal = env.pal;
    widgets::card(p, &pal, r);
    // A card that is bypassed, or whose own switch is off, has its controls drawn faint.
    let faded = card.off || card.head == Some(Some(false));
    let dim = if faded { dimmed(&pal, pal.popup) } else { pal };
    let rack = card.rack.is_some();
    let (head_h, pad) = if rack {
        (RACK_HEAD, RACK_PAD)
    } else {
        (CARD_HEAD, CARD_PAD)
    };
    if !card.bare() {
        // The header: the title takes what the switch and its label leave.
        let [label, switch] = card.head_cells(p);
        let cells = Flex::row()
            .padding(Insets::xy(pad, 0.0))
            .align(Align::Center)
            .layout(
                Rect::new(r.x, r.y, r.w, head_h),
                &[Cell::flex(1.0), label, switch],
            );
        let (title, size) = card.heading();
        let ink = if rack {
            pal.muted
        } else if card.off {
            dim.text
        } else {
            pal.text
        };
        p.text(
            Face::Semibold,
            size,
            cells[0].x,
            cells[0].cy(),
            &title,
            ink,
            (cells[0].w - 8.0).max(0.0),
        );
        if let Some(l) = &card.head_label {
            p.text(
                Face::Semibold,
                SIZE_CAPTION,
                cells[1].x,
                cells[1].cy(),
                l,
                pal.muted,
                cells[1].w,
            );
        }
        if let Some(on) = card.head {
            let hit = env.toggle_hit(on, card.head_bind);
            widgets::switch(p, env, &pal, cells[2], on, hit);
            env.hits.add(hit, cells[2]);
            env.hits.describe(|| {
                (
                    card.head_label
                        .as_deref()
                        .unwrap_or(&card.title)
                        .to_string(),
                    crate::access::Kind::Switch(on),
                )
            });
        }
        widgets::hline(p, &pal, r.x + 1.0, r.y + head_h, r.w - 2.0);
    }
    if rack {
        let body = Insets::new(4.0, head_h + 8.0, 4.0, 8.0).shrink(r);
        for part in &card.parts {
            if let Part::Draw(d) = part {
                (d.f)(p, env, body);
            }
        }
        return;
    }
    let top = if card.bare() {
        BARE_TOP
    } else {
        CARD_HEAD + CARD_HEAD_GAP
    };
    let inner = Insets::new(CARD_PAD, top, CARD_PAD, 0.0).shrink(r);
    let mut y = inner.y;
    for part in &card.parts {
        match part {
            Part::Items(items) => {
                y += draw_items(p, env, &dim, items, Rect::new(inner.x, y, inner.w, 0.0));
            }
            Part::Draw(d) => {
                (d.f)(p, env, Rect::new(inner.x, y, inner.w, d.h));
                y += d.h;
            }
        }
    }
}

/// What kind of line a card belongs on: cards of one kind in a row are one wrapping line of the grid.
fn kind(card: &Card) -> u8 {
    if card.span {
        0
    } else if card.rack.is_some() {
        1
    } else {
        2
    }
}

/// Where the cards go in a column `area.w` wide from `area`'s top: one rectangle per card. Cards on one line are
/// as high as the highest of them. `view_h` is the view's height from `area`'s top: mixer groups are as high as
/// lets their lines fit in it ([`rack_h`]).
pub fn place(p: &mut Painter, area: Rect, cards: &[Card], view_h: f32) -> Vec<Rect> {
    let flex = Flex::row().wrap(true).gap(GRID_GAP).line_gap(GRID_GAP);
    let mut out: Vec<Rect> = Vec::with_capacity(cards.len());
    let mut y = area.y;
    let mut i = 0;
    while i < cards.len() {
        let k = kind(&cards[i]);
        let run = cards[i..].iter().take_while(|c| kind(c) == k).count();
        let cells: Vec<Cell> = if k == 1 {
            // Groups beside each other: with every strip as wide as its name needs only where that saves a line
            // (a window that is a little wider keeps the uniform strips).
            let widths = |p: &mut Painter, compact: bool| -> Vec<f32> {
                cards[i..i + run]
                    .iter()
                    .map(|c| rack_w(p, c, c.rack.as_ref().expect("a rack"), compact).min(area.w))
                    .collect()
            };
            let lines = |ws: &[f32]| -> usize {
                let cells: Vec<Cell> = ws.iter().map(|w| Cell::fixed(*w).cross(1.0)).collect();
                let mut ys: Vec<i32> = flex
                    .layout(Rect::new(area.x, y, area.w, 0.0), &cells)
                    .iter()
                    .map(|r| r.y as i32)
                    .collect();
                ys.dedup();
                ys.len()
            };
            let natural = widths(p, false);
            let compact = widths(p, true);
            let chosen = if lines(&compact) < lines(&natural) {
                compact
            } else {
                natural
            };
            chosen.into_iter().map(Cell::fixed).collect()
        } else {
            cards[i..i + run]
                .iter()
                .map(|c| {
                    if c.span {
                        Cell::fixed(area.w)
                    } else {
                        // As many columns as fit, each stretched so the line is full.
                        Cell::fixed(COL_MIN).grow(1.0)
                    }
                })
                .collect()
        };
        // Once for the widths (a card's height depends on its width), then with the heights.
        let widths = flex.layout(
            Rect::new(area.x, y, area.w, 0.0),
            &cells.iter().map(|c| c.cross(1.0)).collect::<Vec<_>>(),
        );
        let rack_h = if k == 1 {
            let mut ys: Vec<i32> = widths.iter().map(|r| r.y as i32).collect();
            ys.dedup();
            rack_h(view_h - (y - area.y), ys.len())
        } else {
            RACK_H
        };
        let sized: Vec<Cell> = cells
            .iter()
            .zip(&widths)
            .zip(&cards[i..i + run])
            .map(|((cell, at), card)| cell.cross(card_height(p, card, at.w, rack_h)))
            .collect();
        let h = flex.cross_extent(area.w, &sized);
        let mut rects = flex.layout(Rect::new(area.x, y, area.w, h), &sized);
        // The cards of a line share its height.
        for a in 0..rects.len() {
            let line_h = rects
                .iter()
                .filter(|r| r.y == rects[a].y)
                .map(|r| r.h)
                .fold(0.0_f32, f32::max);
            rects[a].h = line_h;
        }
        out.extend(rects);
        y += h + GRID_GAP;
        i += run;
    }
    out
}

/// Lays the cards out and draws them. Returns the height used.
pub fn flow(p: &mut Painter, env: &mut Env, area: Rect, cards: &[Card], view_h: f32) -> f32 {
    let rects = place(p, area, cards, view_h);
    for (card, r) in cards.iter().zip(&rects) {
        draw_card(p, env, card, *r);
    }
    rects
        .iter()
        .map(|r| r.bottom() - area.y)
        .fold(0.0_f32, f32::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdshared_text::Bitmap;
    use mdshared_ui::gfx::Gfx;

    fn placed(cards: &[Card], w: f32) -> Vec<Rect> {
        let (mut bmp, mut gfx) = (Bitmap::new(8, 8), Gfx::new());
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        place(&mut p, Rect::new(10.0, 20.0, w, 0.0), cards, 10_000.0)
    }

    fn plain(n: usize) -> Vec<Card<'static>> {
        (0..n).map(|_| Card::new("Card", vec![])).collect()
    }

    #[test]
    fn cards_fill_the_width_with_no_empty_column() {
        // Room for three columns of 280: two cards share all of the width, three take a column each.
        let two = placed(&plain(2), 900.0);
        assert_eq!((two[0].w, two[1].w), (444.0, 444.0));
        assert_eq!(two[1].right(), 910.0);
        let five = placed(&plain(5), 900.0);
        assert!(five[..3].iter().all(|r| r.w == 292.0 && r.y == 20.0));
        // The last line's two cards share the width again, under the first line.
        assert_eq!((five[3].w, five[4].w), (444.0, 444.0));
        assert_eq!(five[3].y, five[0].bottom() + GRID_GAP);
        // Narrow: one column.
        assert!(
            placed(&plain(4), 300.0)
                .iter()
                .all(|r| r.w == 300.0 && r.x == 10.0)
        );
    }

    #[test]
    fn a_spanning_card_takes_a_line_and_the_cards_of_a_line_share_its_height() {
        let tall = Card::new(
            "Tall",
            vec![
                Item::Note("a note".into()),
                Item::Sub("Sub".into(), String::new()),
            ],
        );
        let cards = vec![
            Card::new("Wide", vec![]).span(),
            tall,
            Card::new("Short", vec![]),
        ];
        let r = placed(&cards, 900.0);
        assert_eq!((r[0].x, r[0].w), (10.0, 900.0));
        assert_eq!(r[1].y, r[0].bottom() + GRID_GAP);
        assert_eq!(r[1].y, r[2].y);
        assert_eq!(r[1].h, r[2].h, "one line, one height");
        assert!(
            r[2].h > r[0].h,
            "the short card is as high as its taller neighbour"
        );
    }

    #[test]
    fn mixer_groups_keep_their_strips_width_and_wrap() {
        let rack = |n: usize| Card::new("Group", vec![]).rack(vec!["Strip".to_string(); n], false);
        let r = placed(&[rack(4), rack(2), rack(6)], 520.0);
        // A strip is 60 px, or what "no meter" needs where the font makes that wider.
        let (mut bmp, mut gfx) = (Bitmap::new(8, 8), Gfx::new());
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let strip = strip_w(&mut p, &["Strip".to_string()], false);
        assert!(strip >= STRIP_W);
        assert_eq!(r[0].w, 4.0 * strip + 8.0);
        assert_eq!(r[1].x, r[0].right() + GRID_GAP);
        // The third does not fit beside them.
        assert!(r[2].y > r[0].y && r[2].x == 10.0);
        assert!(r.iter().all(|c| c.h == RACK_H));
    }

    fn racks() -> [Card<'static>; 3] {
        let rack = |t: &'static str, names: &[&str]| {
            Card::new(t, vec![]).rack(names.iter().map(|n| n.to_string()).collect(), false)
        };
        [
            rack("Group", &["Line In"]),
            rack(
                "Monitoring",
                &["Line In", "External Mic", "SPDIF In", "Mic"],
            ),
            rack(
                "Recording",
                &["Mic", "SPDIF In", "What U Hear", "Line In", "Line"],
            ),
        ]
    }

    /// The widths of `cards` as groups, uniform strips and per-name strips, whatever the font is.
    fn rack_widths(cards: &[Card], compact: bool) -> Vec<f32> {
        let (mut bmp, mut gfx) = (Bitmap::new(8, 8), Gfx::new());
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        cards
            .iter()
            .map(|c| rack_width(&mut p, c, compact))
            .collect()
    }

    fn placed_in(cards: &[Card], w: f32, view_h: f32) -> Vec<Rect> {
        let (mut bmp, mut gfx) = (Bitmap::new(8, 8), Gfx::new());
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        place(&mut p, Rect::new(10.0, 20.0, w, 0.0), cards, view_h)
    }

    #[test]
    fn strips_are_as_wide_as_the_names_only_where_that_saves_a_line() {
        let cards = racks();
        let (nat, com) = (rack_widths(&cards, false), rack_widths(&cards, true));
        assert!(com[1] < nat[1], "the names' own widths are narrower");
        // Room for the first two groups with uniform strips: one line, the uniform widths.
        let r = placed_in(&cards[..2], nat[0] + GRID_GAP + nat[1], 10_000.0);
        assert_eq!(r[0].y, r[1].y);
        assert_eq!((r[0].w, r[1].w), (nat[0], nat[1]));
        // A little less: only the narrow strips fit them both on a line, so they are used.
        let r = placed_in(&cards[..2], com[0] + GRID_GAP + com[1], 10_000.0);
        assert_eq!(r[0].y, r[1].y);
        assert_eq!((r[0].w, r[1].w), (com[0], com[1]));
        let wide = placed_in(&cards, 4.0 * (nat[0] + nat[1] + nat[2]), 10_000.0);
        assert!(wide.iter().all(|c| c.y == 20.0 && c.h == RACK_H));
        assert_eq!(wide[1].w, nat[1]);
    }

    #[test]
    fn a_strip_never_leaves_its_group_however_narrow_the_area() {
        let cards = racks();
        let (mut bmp, mut gfx) = (Bitmap::new(8, 8), Gfx::new());
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let names = &cards[2].rack.as_ref().unwrap().names;
        for room in [900.0, 400.0, 300.0, 200.0, 120.0] {
            let w = strip_widths(&mut p, names, false, room);
            assert_eq!(w.len(), names.len());
            let uniform = strip_w(&mut p, names, false) * names.len() as f32;
            if uniform <= room {
                assert!(w.iter().all(|x| *x == w[0]), "uniform with room: {w:?}");
            }
            assert!(w.iter().sum::<f32>() <= room + 0.01, "{room}: {w:?}");
        }
        // A group wider than its area is the area's width.
        let r = placed_in(&cards[2..], 150.0, 10_000.0);
        assert_eq!(r[0].w, 150.0);
    }

    #[test]
    fn groups_are_220_px_high_at_the_least_and_340_at_the_most() {
        let cards = racks();
        // The area is as wide as the wider of the two big groups: two lines of groups, in any font.
        let com = rack_widths(&cards, true);
        let narrow = com[1].max(com[2]);
        let high = |view_h: f32| {
            let r = placed_in(&cards[1..], narrow, view_h);
            assert!(r[1].y > r[0].y, "two lines");
            r[0].h
        };
        assert_eq!(high(10_000.0), RACK_H);
        assert_eq!(high(2.0 * 300.0 + GRID_GAP), 300.0);
        assert_eq!(high(100.0), RACK_MIN_H);
        assert_eq!(high(-50.0), RACK_MIN_H);
    }

    #[test]
    fn a_group_is_as_high_as_lets_its_lines_fit_the_view_between_the_least_and_340() {
        assert_eq!(rack_h(2000.0, 1), RACK_H);
        assert_eq!(rack_h(2000.0, 2), RACK_H);
        assert_eq!(rack_h(500.0, 2), 244.0);
        assert_eq!(rack_h(100.0, 2), RACK_MIN_H);
        assert_eq!(rack_h(0.0, 0), RACK_MIN_H);
    }

    /// A strip is wide enough for what it says when it has no level, whatever the font.
    #[test]
    fn a_strip_has_room_for_no_meter() {
        let (mut bmp, mut gfx) = (Bitmap::new(8, 8), Gfx::new());
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let words = p.measure(Face::Ui, SIZE_SMALL, crate::levels::NO_METER);
        assert!(no_meter_w(&mut p) >= words + 5.0);
        let short = vec!["A".to_string()];
        assert!(strip_w(&mut p, &short, false) >= no_meter_w(&mut p));
        let uniform = strip_w(&mut p, &short, false);
        assert!(strip_widths(&mut p, &short, false, uniform + 0.5)[0] >= no_meter_w(&mut p));
        assert!(compact_widths(&mut p, &short, false)[0] >= no_meter_w(&mut p));
    }
}
