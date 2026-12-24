//! What a region of the frame does when it is clicked ([`Hit`]), why a control writes nothing ([`Why`]), what a
//! control is bound to ([`Bind`]), what the keyboard has ([`Focus`]), and the regions a frame recorded ([`Hits`]).
//!
//! Nothing here draws. The window owns the events: it asks [`Hits`] what is under the pointer and acts on the
//! [`Hit`] it gets.

use crate::os::Os;
use mdshared_ui::gfx::Rect;

use crate::intent::{Setting, Val};
use crate::model::Page;

/// What a click on a region does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hit {
    Nav(Page),
    /// A stage of the Signal chain: opens the page, but hovers and presses on its own (several share a page).
    Stage(Page, u8),
    /// The "Signal chain" button of a page opened from a chain stage: back to the chain, focus on that stage.
    Back,
    Settings,
    Retry,
    Refresh,
    Min,
    Max,
    Close,
    /// The empty part of the title row: drags the window.
    Drag,
    /// A click writes this value of this setting to the G6.
    Set(Setting, Val),
    /// A slider of this setting: pressed, it is taken hold of and dragged.
    Slide(Setting),
    /// The Equalizer page's Bass or Treble slider: a second slider of its band, moved in whole dB, with a focus of its
    /// own (`pages::TONE_BANDS`).
    Tone(Setting),
    /// An EQ band's handle on the curve: pressed near the handle, it is taken hold of and dragged up and down.
    Handle(Setting),
    /// A dropdown of this setting: a click opens its choices.
    Open(Setting),
    /// A device control the window doesn't change: the pointer says so and a tip says why.
    Inert(Why),
    /// The open colour picker covers this: what is under it can't be hit until it closes.
    Blocked,
    /// A one-off job the window runs: a test sound, or a change to its saved lighting.
    Run(Job),
    /// An endpoint's gear (an index into `model::OS_ENDPOINTS`): opens or closes its Windows settings (Audio Quality,
    /// balance, the two defaults) under its row, as SBC's per-endpoint settings button.
    Gear(u8),
    /// A row's label: nothing to click, it only carries the row's tip.
    Label,
}

/// What a [`Hit::Run`] does. None of it is a G6 setting: the tests play sound through Windows, the saved lighting
/// lives in the per-user data folder (`g6_device::lighting_store`), and a settings profile is a file the person
/// chooses (its writes then go as the settings' own).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Job {
    /// Noise on one speaker (an index into `g6_osaudio::signal::SPEAKER_BITS`) of the G6 playback endpoint, or on
    /// each in turn (`ALL_SPEAKERS`).
    SpeakerTest(u8),
    /// SBC's Voice Morph "Test": record the External Mic, then play it back.
    VoiceTest,
    /// Keep the colour shown as a swatch.
    SaveSwatch,
    /// Drop the colour shown from the saved swatches.
    RemoveSwatch,
    /// Keep the lighting shown as a new lighting profile.
    SaveLighting,
    /// Apply a saved lighting profile.
    ApplyLighting(Saved),
    /// Delete a saved lighting profile.
    DeleteLighting(Saved),
    /// Save the settings to a file, or load them from one: `g6 --profile-save` / `--profile-load`.
    Profile(crate::intent::ProfileFile),
    Update(crate::update::Action),
}

/// A saved lighting profile by its name (as the store compares names: whatever the case), not by its place in the
/// list: when one is deleted the next takes its place, and the press that deleted the first must not be one on it too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Saved(u64);

impl Saved {
    pub fn of(name: &str) -> Saved {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        name.to_ascii_lowercase().hash(&mut h);
        Saved(h.finish())
    }
}

/// [`Job::SpeakerTest`] on every speaker of the setup.
pub const ALL_SPEAKERS: u8 = u8::MAX;

/// Why a control doesn't write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Why {
    /// Windows' setting that this window doesn't change (the mixer's "Mute mix").
    Windows,
    /// Windows has no G6 endpoint or part for this strip on this PC.
    NoEndpoint,
    /// Windows reports no level range for this part, so its level can't be set.
    NoRange,
    /// The speaker setup: how SoundBlaster Command writes it isn't known (step G9).
    SpeakerSetup,
    /// Music's colour is the Music effect's: there is nothing to change while another effect (or none) runs.
    NeedsMusic,
    /// The period applies to Pulsate and Cycle only (Music keeps its own).
    NeedsPeriodEffect,
    /// The command line has no write for this choice.
    NoWrite,
    /// The G6 is away.
    Away,
    /// The G6 hasn't been read yet.
    NotRead,
    /// The first status read is still running (or the last status is still a cache): the values may be drawn, but
    /// nothing can be written until the G6 answers.
    Reading,
    /// The light can't be turned on without a colour, and the G6 can't be asked for its colour.
    NoColour,
    /// The preset's curve depends on the output, which isn't known.
    NoOutput,
    /// The endpoint's formats are still being asked for.
    FormatsPending,
    /// Windows lists no format for the endpoint.
    NoFormats,
    /// The endpoint doesn't allow exclusive mode, so Windows won't say which formats it takes.
    ExclusiveNotAllowed,
    /// Another application holds the endpoint in exclusive mode.
    DeviceInUse,
    /// A Voice Morph voice is picked only while Voice Morph is on.
    NeedsVoiceMorph,
    /// The Smart Volume mode is picked only while Smart Volume is on.
    NeedsSmartVolume,
    /// The G6 records nothing while Direct mode is on.
    DirectMode,
    /// Already Windows' default: Windows has no "not default", another device is made the default instead.
    AlreadyDefault,
    CheckingUpdate,
    /// A Windows sound setting on a platform that has none.
    NotWindows,
}

impl Why {
    /// The tip over the control.
    pub fn text(self) -> &'static str {
        match self {
            Why::Windows => {
                "Read only: this is Windows' setting, and this one isn't changed from here. Change it in Windows' sound settings."
            }
            Why::NoEndpoint => Os::says(
                "Read only: Windows has no G6 endpoint for this strip on this PC.",
                "Read only: macOS shows no volume for this on the G6.",
                "Read only: this system shows no G6 control for this strip (on Linux: no ALSA control).",
            ),
            Why::NoRange => {
                "Read only: Windows doesn't report this part's level range, so its level can't be set."
            }
            Why::SpeakerSetup => {
                "Windows keeps one speaker setup for the G6's playback endpoint: it is set on the Playback page, on the row of the output in use."
            }
            Why::NeedsMusic => "Needs the Music effect.",
            Why::NeedsPeriodEffect => "Needs the Pulsate or Cycle effect running.",
            Why::NoWrite => "Read only: the command line has no write for this choice.",
            Why::Away => "The G6 is not connected.",
            Why::NotRead => "Not read from the G6 yet.",
            Why::Reading => "Reading the G6…",
            Why::NoColour => {
                "The G6 can't be asked which colour it had: pick a colour below to turn the light on."
            }
            Why::NoOutput => "The output isn't known, so the preset's curve can't be chosen.",
            Why::FormatsPending => Os::says(
                "Asking Windows which formats this endpoint takes…",
                "Asking macOS which formats the G6 takes…",
                "Asking the system which formats this endpoint takes…",
            ),
            Why::NoFormats => Os::says(
                "Windows lists no format for this endpoint.",
                "macOS lists no format for the G6.",
                "The system lists no format for this endpoint.",
            ),
            Why::ExclusiveNotAllowed => {
                "Windows won't list this endpoint's formats: \"Allow applications to take exclusive control\" is off in its Advanced properties."
            }
            Why::DeviceInUse => {
                "Windows won't list this endpoint's formats: another application is using it in exclusive mode."
            }
            Why::NeedsVoiceMorph => "Needs Voice Morph.",
            Why::NeedsSmartVolume => "Needs Smart Vol on.",
            Why::DirectMode => {
                "The G6 doesn't record in Direct Mode. Turn Direct Mode off to use this."
            }
            Why::CheckingUpdate => "Checking for updates.",
            Why::AlreadyDefault => Os::says(
                "Already the default. Windows has no \"not default\": make another device the default to change it.",
                "Already the default. macOS has no \"not default\": make another device the default to change it.",
                "Already the default: make another device the default to change it.",
            ),
            Why::NotWindows => "A Windows sound setting: not available on this system.",
        }
    }
}

/// What a control is bound to: the setting it writes, or why it writes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bind {
    Live(Setting),
    Off(Why),
}

/// What the keyboard has: a slider (the arrow keys move it), a choice of segments (the arrow keys change it) or a
/// button (Enter and Space press it). A switch and a choice are named by their setting alone, since their hits
/// carry the value a click writes, and a switch's flips with every click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Slide(Setting),
    /// The Bass or Treble slider of this band (`Hit::Tone`).
    Tone(Setting),
    Stage(Page, u8),
    Switch(Setting),
    /// A segmented choice, one stop for all its segments.
    Choice(Setting),
    /// One of a row of things to press (a colour swatch, the effect's Faster and Slower): which row of this setting's,
    /// and which in it. The arrow keys go along the row; Enter or Space presses.
    Pick(Setting, u8, u8),
    /// A dropdown, or the Lighting page's Colour row: Enter or Space opens it.
    Open(Setting),
    Back,
    /// A row's push button that runs a job (a profile's Save… or Load…): Enter or Space runs it.
    Run(Job),
    /// An endpoint's gear.
    Gear(u8),
    /// A page's entry in the sidebar; the arrow keys go along the list.
    Nav(Page),
    /// One of the sidebar's own controls, whose setting a page draws too.
    Side(Side),
    /// The title row's Settings button.
    Settings,
    Retry,
    Refresh,
}

/// The sidebar's controls that a page can show as well: the same setting, but a stop and a ring of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Output,
    Mute,
    Volume,
}

/// The parts of the window, in the order Tab goes through them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Zone {
    Sidebar,
    /// The banner over the page, which doesn't scroll with it.
    Banner,
    #[default]
    Page,
    Title,
}

impl Focus {
    /// The focus a region gives, for the regions the keyboard reaches. No wildcard: a new kind of region has to say
    /// here how the keyboard gets to it.
    pub fn of(hit: Hit) -> Option<Focus> {
        match hit {
            Hit::Slide(s) => Some(Focus::Slide(s)),
            Hit::Tone(s) => Some(Focus::Tone(s)),
            Hit::Stage(p, i) => Some(Focus::Stage(p, i)),
            Hit::Set(s, Val::On(_)) => Some(Focus::Switch(s)),
            Hit::Set(s, Val::Int(_)) => Some(Focus::Choice(s)),
            Hit::Back => Some(Focus::Back),
            Hit::Run(j) => Some(Focus::Run(j)),
            Hit::Open(s) => Some(Focus::Open(s)),
            Hit::Gear(i) => Some(Focus::Gear(i)),
            Hit::Nav(p) => Some(Focus::Nav(p)),
            Hit::Settings => Some(Focus::Settings),
            Hit::Retry => Some(Focus::Retry),
            Hit::Refresh => Some(Focus::Refresh),
            // The band's own upright slider writes the same value and has the keyboard.
            Hit::Handle(_) => None,
            // The system's keys do these (Alt+F4, Win+Up and Win+Down), as in every window.
            Hit::Min | Hit::Max | Hit::Close => None,
            Hit::Drag | Hit::Inert(_) | Hit::Blocked | Hit::Label => None,
        }
    }

    /// The same control in `zone`: the sidebar's has a focus of its own.
    fn in_zone(self, zone: Zone) -> Focus {
        match (zone, self) {
            (Zone::Sidebar, Focus::Choice(Setting::Output)) => Focus::Side(Side::Output),
            (Zone::Sidebar, Focus::Switch(Setting::MasterMute)) => Focus::Side(Side::Mute),
            (Zone::Sidebar, Focus::Slide(Setting::MasterVolume)) => Focus::Side(Side::Volume),
            (_, f) => f,
        }
    }

    /// The setting of a slider that has the keyboard (an upright one or a Bass/Treble one).
    pub fn slider(self) -> Option<Setting> {
        match self {
            Focus::Slide(s) | Focus::Tone(s) => Some(s),
            Focus::Side(Side::Volume) => Some(Setting::MasterVolume),
            _ => None,
        }
    }

    /// The setting of a switch that has the keyboard.
    pub fn switch(self) -> Option<Setting> {
        match self {
            Focus::Switch(s) => Some(s),
            Focus::Side(Side::Mute) => Some(Setting::MasterMute),
            _ => None,
        }
    }

    /// The setting of a segmented choice that has the keyboard.
    pub fn choice(self) -> Option<Setting> {
        match self {
            Focus::Choice(s) => Some(s),
            Focus::Side(Side::Output) => Some(Setting::Output),
            _ => None,
        }
    }
}

/// A control the keyboard reaches: what it is called, what Enter or Space does (for a choice, its first segment) and
/// its whole rectangle, whether or not it is scrolled into view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub focus: Focus,
    pub hit: Hit,
    pub rect: Rect,
    pub zone: Zone,
    /// The row or list it belongs to ([`Hits::begin_group`]): Tab stops once for all of it.
    group: Option<u16>,
    /// Tab enters its group here.
    lead: bool,
}

/// Where a stop stands in the Tab order, kept so that Tab goes on from there once the control is gone.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub focus: Focus,
    /// The other stops then, from the one after it round to the one before.
    round: Vec<Focus>,
}

impl Place {
    /// The place of a page's entry in the sidebar, where Tab goes on from after a change of page.
    pub fn nav(page: Page) -> Place {
        Place {
            focus: Focus::Nav(page),
            round: Vec::new(),
        }
    }
}

/// The regions the last frame drew, in drawing order; the one drawn last is on top.
#[derive(Clone, Debug, Default)]
pub struct Hits {
    regions: Vec<(Hit, Rect)>,
    /// The rectangles of sliders and handles as drawn, before the view cut them.
    whole: Vec<(Hit, Rect)>,
    tips: Vec<(Rect, String)>,
    /// What the keyboard reaches, whole and in drawing order.
    stops: Vec<Stop>,
    /// The segments of each choice, in order.
    choices: Vec<(Focus, Vec<Hit>)>,
    /// The sliders drawn as dials (`crate::dial`): dragged up and down from where they stand.
    dials: Vec<Setting>,
    /// The part of the window being drawn.
    pub zone: Zone,
    groups: u16,
    pub(crate) access: Option<Box<crate::access::Regions>>,
}

impl Hit {
    pub(crate) fn slider_setting(self) -> Option<Setting> {
        match self {
            Self::Slide(s) | Self::Tone(s) | Self::Handle(s) => Some(s),
            _ => None,
        }
    }

    /// Whether a click on the region does anything: the title row drags the window, a read-only control is inert,
    /// and what the open colour picker covers is not there to be hit.
    pub fn acts(self) -> bool {
        !matches!(self, Hit::Drag | Hit::Inert(_) | Hit::Blocked | Hit::Label)
    }
}

impl Hits {
    /// Records a region. One that acts is a stop of the keyboard's too, whole (`clip_from` cuts the regions to the
    /// view, and Tab reaches a control scrolled out of sight); an inert one is not.
    pub fn add(&mut self, hit: Hit, r: Rect) {
        if let Some(focus) = self.name(hit) {
            self.stop(focus, hit, r, None, false);
        }
        self.add_region(hit, r, self.name(hit));
    }

    fn add_region(&mut self, hit: Hit, r: Rect, focus: Option<Focus>) {
        if let Some(access) = &mut self.access {
            access.record(hit, r, self.regions.len(), focus);
        }
        if matches!(hit, Hit::Slide(_) | Hit::Tone(_)) {
            self.whole.push((hit, r));
        }
        self.regions.push((hit, r));
    }

    fn stop(&mut self, focus: Focus, hit: Hit, rect: Rect, group: Option<u16>, lead: bool) {
        // Each control once.
        if hit.acts() && !self.stops.iter().any(|s| s.focus == focus) {
            self.stops.push(Stop {
                focus,
                hit,
                rect,
                zone: self.zone,
                group,
                lead,
            });
        }
    }

    /// What the keyboard calls the control whose click is `hit`, in the part of the window being drawn.
    pub fn name(&self, hit: Hit) -> Option<Focus> {
        Focus::of(hit).map(|f| f.in_zone(self.zone))
    }

    /// A segmented choice in `r`: a region for each segment, and one stop for them all. A choice with no segment that
    /// acts has none.
    pub fn add_choice(&mut self, hits: &[Hit], rects: &[Rect], r: Rect) {
        if let Some(first) = hits.iter().copied().find(|h| h.acts())
            && let Some(focus) = self.name(first)
        {
            self.stop(focus, first, r, None, false);
            self.choices.push((focus, hits.to_vec()));
        }
        for (hit, rc) in hits.iter().zip(rects) {
            self.add_region(*hit, *rc, self.name(*hit));
        }
    }

    /// The segments of a choice that has the keyboard, in order.
    pub fn choice(&self, f: Focus) -> Option<&[Hit]> {
        self.choices
            .iter()
            .find(|(g, _)| *g == f)
            .map(|(_, hits)| hits.as_slice())
    }

    /// Starts a row or list that Tab stops at once and the arrow keys go along; its regions are added with
    /// [`Hits::add_in_group`].
    pub fn begin_group(&mut self) -> u16 {
        self.groups += 1;
        self.groups
    }

    /// A region of group `g`, called `focus`; Tab enters the group at the one that is `lead`, or at its first.
    pub fn add_in_group(&mut self, g: u16, focus: Focus, lead: bool, hit: Hit, r: Rect) {
        self.stop(focus, hit, r, Some(g), lead);
        self.add_region(hit, r, Some(focus));
    }

    /// How many rows of [`Focus::Pick`]s of `s` there are so far: the number of the next one.
    pub fn pick_rows(&self, s: Setting) -> u8 {
        self.stops
            .iter()
            .filter_map(|t| match t.focus {
                Focus::Pick(of, row, _) if of == s => Some(row + 1),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// The controls of the row or list `f` is in, in order; none when it is in none.
    pub fn group_of(&self, f: Focus) -> Vec<Stop> {
        let group = self
            .stops
            .iter()
            .find(|s| s.focus == f)
            .and_then(|s| s.group);
        self.stops
            .iter()
            .filter(|s| group.is_some() && s.group == group)
            .copied()
            .collect()
    }

    /// Marks the slider of `s` as a dial.
    pub fn add_dial(&mut self, s: Setting) {
        self.dials.push(s);
    }

    /// Whether the slider of `s` was drawn as a dial.
    pub fn is_dial(&self, s: Setting) -> bool {
        self.dials.contains(&s)
    }

    /// What Tab goes through: the sidebar, the banner, the page and the title row, each in drawing order. A group is
    /// one stop: `from` when the keyboard is in it, else where Tab enters it.
    pub fn tab_order(&self, from: Option<Focus>) -> Vec<Stop> {
        let entry = |g: u16| {
            let of = |s: &&Stop| s.group == Some(g);
            let all = || self.stops.iter().filter(of);
            all()
                .find(|s| Some(s.focus) == from)
                .or_else(|| all().find(|s| s.lead))
                .or_else(|| all().next())
                .map(|s| s.focus)
        };
        let mut out: Vec<Stop> = self
            .stops
            .iter()
            .filter(|s| s.group.is_none_or(|g| entry(g) == Some(s.focus)))
            .copied()
            .collect();
        out.sort_by_key(|s| s.zone);
        out
    }

    /// Where Tab (`back`: Shift+Tab) goes from `from`, round at the ends; from nowhere, to the first (the last). When
    /// the control at `from` is gone, it goes to the next of those that came after it (before it) and are still there.
    pub fn tab_to(&self, from: Option<&Place>, back: bool) -> Option<Stop> {
        let order = self.tab_order(from.map(|p| p.focus));
        let n = order.len();
        if n == 0 {
            return None;
        }
        let find = |f: &Focus| order.iter().position(|s| s.focus == *f);
        let beside = from.and_then(|p| match find(&p.focus) {
            Some(i) if back => Some((i + n - 1) % n),
            Some(i) => Some((i + 1) % n),
            None if back => p.round.iter().rev().find_map(find),
            None => p.round.iter().find_map(find),
        });
        let to = beside.unwrap_or(if back { n - 1 } else { 0 });
        order.get(to).copied()
    }

    /// Where `f` stands in the Tab order; none when it isn't drawn or is inert now.
    pub fn place(&self, f: Focus) -> Option<Place> {
        let mut round: Vec<Focus> = self.tab_order(Some(f)).iter().map(|s| s.focus).collect();
        let i = round.iter().position(|g| *g == f)?;
        round.rotate_left(i);
        round.remove(0);
        Some(Place { focus: f, round })
    }

    /// The control the keyboard's focus names this frame; none when it isn't drawn or is inert now.
    pub fn focused(&self, f: Focus) -> Option<Stop> {
        self.stops.iter().find(|s| s.focus == f).copied()
    }

    /// The stop of the control under the point: a choice for any of its segments, and for a handle on the EQ curve
    /// its band's slider.
    pub fn stop_at(&self, x: f32, y: f32) -> Option<Focus> {
        let hit = self.at(x, y)?;
        if let Hit::Handle(s) = hit {
            return self.focused(Focus::Slide(s)).map(|s| s.focus);
        }
        self.stops
            .iter()
            .rev()
            .filter(|s| s.rect.contains(x, y))
            .find(|s| s.hit == hit || self.choice(s.focus).is_some_and(|c| c.contains(&hit)))
            .map(|s| s.focus)
    }

    /// A tip for the control whose region is `r` (shown while it is the one under the pointer).
    pub fn add_tip(&mut self, r: Rect, text: impl Into<String>) {
        let text = text.into();
        if let Some(access) = &mut self.access {
            access.help_at(r, &text);
        }
        self.tips.push((r, text));
    }

    /// The tip for the region at the point, if its top region is one that has a tip.
    pub fn tip_at(&self, x: f32, y: f32) -> Option<(Rect, &str)> {
        let (_, top) = self.at_rect(x, y)?;
        self.tips
            .iter()
            .rev()
            .find(|(r, _)| *r == top && r.contains(x, y))
            .map(|(r, t)| (*r, t.as_str()))
    }

    /// The last region added since the mark `start` (`len` before a control was drawn): the control's own.
    pub fn last_from(&self, start: usize) -> Option<(Hit, Rect)> {
        self.regions.get(start..).and_then(|t| t.last()).copied()
    }

    /// How many regions there are; a mark for `clip_from`.
    pub fn len(&self) -> usize {
        self.regions.len()
    }

    /// The regions added since `start` are only where `view` is: each is cut to it, and one entirely outside it is
    /// dropped. A page that scrolls draws its controls where they would be; the part scrolled out of sight is not
    /// there to be hit. A control's tip is cut with it.
    pub fn clip_from(&mut self, start: usize, view: Rect) {
        if let Some(access) = &mut self.access {
            access.clip_from(start, view);
        }
        let tail = self.regions.split_off(start.min(self.regions.len()));
        for (hit, r) in tail {
            let (x0, y0) = (r.x.max(view.x), r.y.max(view.y));
            let (x1, y1) = (r.right().min(view.right()), r.bottom().min(view.bottom()));
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            // One wholly in view stays exactly as it was: `(x + w) - x` need not give `w` back, and its tip is found by
            // this rectangle.
            let whole =
                x0 == r.x && y0 == r.y && r.right() <= view.right() && r.bottom() <= view.bottom();
            let cut = if whole {
                r
            } else {
                Rect::new(x0, y0, x1 - x0, y1 - y0)
            };
            for (tip, _) in self.tips.iter_mut().filter(|(tip, _)| *tip == r) {
                *tip = cut;
            }
            self.regions.push((hit, cut));
        }
    }

    /// The region under the point and what it does.
    pub fn at_rect(&self, x: f32, y: f32) -> Option<(Hit, Rect)> {
        self.regions
            .iter()
            .rev()
            .find(|(_, r)| r.contains(x, y))
            .copied()
    }

    pub fn at(&self, x: f32, y: f32) -> Option<Hit> {
        self.regions
            .iter()
            .rev()
            .find(|(_, r)| r.contains(x, y))
            .map(|(h, _)| *h)
    }

    /// Every region, in drawing order.
    #[cfg(test)]
    pub fn iter(&self) -> impl Iterator<Item = (Hit, Rect)> + '_ {
        self.regions.iter().copied()
    }

    /// Records a region's whole rectangle, apart from the regions: [`Hits::clip_from`] cuts those to the scrolled view,
    /// and a control whose arithmetic needs the geometry it was drawn with (the EQ handles') reads it back here.
    pub fn add_whole(&mut self, hit: Hit, r: Rect) {
        self.whole.push((hit, r));
    }

    /// The rectangle [`Hits::add_whole`] recorded for `hit`.
    pub fn whole_of(&self, hit: Hit) -> Option<Rect> {
        self.whole
            .iter()
            .rev()
            .find(|(h, _)| *h == hit)
            .map(|(_, r)| *r)
    }

    /// The page's live sliders and where they were drawn, in drawing order, whether or not they are in view (the
    /// regions themselves are cut to the view, and a slider scrolled out of it is not there to be hit). The
    /// sidebar's comes last.
    #[cfg(test)]
    pub fn slides(&self) -> impl Iterator<Item = (Setting, Rect)> + '_ {
        self.whole.iter().filter_map(|(h, r)| match h {
            Hit::Slide(s) => Some((*s, *r)),
            _ => None,
        })
    }

    /// The whole rectangle a slider region at the point was drawn in, before the view cut it: what its orientation and
    /// travel are read from. `cut` when no whole one holds the point.
    pub fn whole_slider_at(&self, hit: Hit, cut: Rect, x: f32, y: f32) -> Rect {
        self.whole
            .iter()
            .rev()
            .find(|(h, r)| *h == hit && r.contains(x, y))
            .map_or(cut, |(_, r)| *r)
    }

    /// Whether the slider a focus names was drawn live this frame, in view or not.
    pub fn has_slider(&self, f: Focus) -> bool {
        f.slider().is_some() && self.focused(f).is_some()
    }

    pub fn rect_of(&self, hit: Hit) -> Option<Rect> {
        self.regions
            .iter()
            .rev()
            .find(|(h, _)| *h == hit)
            .map(|(_, r)| *r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slider keeps where it was drawn: scrolled out of the view, or added after `clip_from` (the sidebar's), it is
    /// still in the list the keyboard walks.
    #[test]
    fn a_slider_cut_by_the_view_keeps_its_whole_rectangle() {
        let mut h = Hits::default();
        let s = Setting::MasterVolume;
        let whole = Rect::new(0.0, 90.0, 200.0, 20.0);
        h.add(Hit::Slide(s), whole);
        h.clip_from(0, Rect::new(0.0, 100.0, 8.0, 100.0));
        let (hit, cut) = h.at_rect(4.0, 105.0).expect("the part in view");
        // Cut, it is taller than wide; whole, it lies flat.
        assert!(cut.h > cut.w);
        assert_eq!(h.whole_slider_at(hit, cut, 4.0, 105.0), whole);
    }

    /// A label's width comes from its font, so it is seldom one that `(x + w) - x` gives back.
    #[test]
    fn a_control_in_view_keeps_its_tip_whatever_its_width() {
        let r = (1..1000)
            .map(|i| Rect::new(233.3, 10.0, i as f32 * 0.137, 20.0))
            .find(|r| r.right() - r.x != r.w)
            .expect("a width that rounds");
        let mut h = Hits::default();
        h.add(Hit::Slide(Setting::MasterVolume), r);
        h.add_tip(r, "why");
        h.clip_from(0, Rect::new(0.0, 0.0, 800.0, 600.0));
        assert_eq!(h.tip_at(r.cx(), r.cy()), Some((r, "why")));
    }

    #[test]
    fn a_control_cut_by_the_view_keeps_its_tip_on_the_part_in_view() {
        let mut h = Hits::default();
        let r = Rect::new(0.0, 90.0, 200.0, 20.0);
        h.add(Hit::Slide(Setting::MasterVolume), r);
        h.add_tip(r, "why");
        h.clip_from(0, Rect::new(0.0, 100.0, 300.0, 100.0));
        let in_view = Rect::new(0.0, 100.0, 200.0, 10.0);
        assert_eq!(h.tip_at(50.0, 105.0), Some((in_view, "why")));
        assert_eq!(h.tip_at(50.0, 95.0), None);
    }

    #[test]
    fn sliders_are_listed_whole_whether_or_not_they_are_in_view() {
        let mut h = Hits::default();
        let start = h.len();
        let (a, b) = (Setting::EffectLevel(0), Setting::EffectLevel(1));
        h.add(Hit::Slide(a), Rect::new(0.0, 10.0, 100.0, 20.0));
        h.add(Hit::Slide(b), Rect::new(0.0, 500.0, 100.0, 20.0));
        h.clip_from(start, Rect::new(0.0, 0.0, 200.0, 100.0));
        h.add(
            Hit::Slide(Setting::MasterVolume),
            Rect::new(0.0, 600.0, 100.0, 20.0),
        );
        assert!(h.rect_of(Hit::Slide(b)).is_none(), "cut out of the hits");
        let all: Vec<Setting> = h.slides().map(|(s, _)| s).collect();
        assert_eq!(all, [a, b, Setting::MasterVolume]);
    }

    #[test]
    fn hits_answer_the_last_one_drawn() {
        let mut h = Hits::default();
        h.add(Hit::Drag, Rect::new(0.0, 0.0, 100.0, 40.0));
        h.add(Hit::Close, Rect::new(50.0, 0.0, 50.0, 40.0));
        assert_eq!(h.at(60.0, 10.0), Some(Hit::Close));
        assert_eq!(h.at(10.0, 10.0), Some(Hit::Drag));
        assert_eq!(h.at(10.0, 50.0), None);
        assert_eq!(h.rect_of(Hit::Close).map(|r| r.x), Some(50.0));
    }
}
