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
    /// Apply saved lighting profile `n`.
    ApplyLighting(u8),
    /// Delete saved lighting profile `n`.
    DeleteLighting(u8),
    /// Save the settings to a file, or load them from one: `g6 --profile-save` / `--profile-load`.
    Profile(crate::intent::ProfileFile),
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
    /// Already Windows' default: Windows has no "not default", another device is made the default instead.
    AlreadyDefault,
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

/// What the keyboard has: a slider (the arrow keys move it) or a button (Enter and Space press it). A switch is
/// named by its setting alone, since its hit carries the value the next click writes and that flips with every click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Slide(Setting),
    /// The Bass or Treble slider of this band (`Hit::Tone`).
    Tone(Setting),
    Stage(Page, u8),
    Switch(Setting),
    Back,
    /// A row's push button that runs a job (a profile's Save… or Load…): Enter or Space runs it.
    Run(Job),
}

impl Focus {
    /// The focus a region gives, for the regions the keyboard reaches (an inert one gives none).
    pub fn of(hit: Hit) -> Option<Focus> {
        match hit {
            Hit::Slide(s) => Some(Focus::Slide(s)),
            Hit::Tone(s) => Some(Focus::Tone(s)),
            Hit::Stage(p, i) => Some(Focus::Stage(p, i)),
            Hit::Set(s, _) => Some(Focus::Switch(s)),
            Hit::Back => Some(Focus::Back),
            Hit::Run(j) => Some(Focus::Run(j)),
            _ => None,
        }
    }

    /// The setting of a slider that has the keyboard (an upright one or a Bass/Treble one).
    pub fn slider(self) -> Option<Setting> {
        match self {
            Focus::Slide(s) | Focus::Tone(s) => Some(s),
            _ => None,
        }
    }
}

/// The regions the last frame drew, in drawing order; the one drawn last is on top.
#[derive(Clone, Debug, Default)]
pub struct Hits(
    Vec<(Hit, Rect)>,
    Vec<(Hit, Rect)>,
    Vec<(Rect, String)>,
    /// What Tab reaches (the sliders and the focusable buttons), whole and in drawing order.
    Vec<(Hit, Rect)>,
    /// The sliders drawn as dials (`crate::dial`): dragged up and down from where they stand.
    Vec<Setting>,
);

impl Hit {
    /// Whether a click on the region does anything: the title row drags the window, a read-only control is inert,
    /// and what the open colour picker covers is not there to be hit.
    pub fn acts(self) -> bool {
        !matches!(self, Hit::Drag | Hit::Inert(_) | Hit::Blocked | Hit::Label)
    }
}

impl Hits {
    pub fn add(&mut self, hit: Hit, r: Rect) {
        // A slider keeps where it was drawn, whole: `clip_from` cuts the regions to the view, and the keyboard
        // reaches a slider scrolled out of sight.
        if matches!(hit, Hit::Slide(_) | Hit::Tone(_)) {
            self.1.push((hit, r));
            self.3.push((hit, r));
        }
        self.0.push((hit, r));
    }

    /// Marks the slider of `s` as a dial.
    pub fn add_dial(&mut self, s: Setting) {
        self.4.push(s);
    }

    /// Whether the slider of `s` was drawn as a dial.
    pub fn is_dial(&self, s: Setting) -> bool {
        self.4.contains(&s)
    }

    /// A region the keyboard reaches with Tab (a chain stage, a switch, the back button), kept whole like a slider's
    /// so one scrolled out of view is reached and scrolled to. An inert region is added but not reachable.
    pub fn add_focusable(&mut self, hit: Hit, r: Rect) {
        if hit.acts() && !matches!(hit, Hit::Slide(_) | Hit::Tone(_)) && Focus::of(hit).is_some() {
            self.3.push((hit, r));
        }
        self.add(hit, r);
    }

    /// What Tab goes through, in drawing order with the sidebar's slider last: the focusable regions and the
    /// sliders, each once, with the region's hit (what Enter or Space does) and its whole rectangle.
    pub fn focus_order(&self) -> Vec<(Focus, Hit, Rect)> {
        let mut out: Vec<(Focus, Hit, Rect)> = Vec::new();
        for (h, r) in &self.3 {
            if let Some(f) = Focus::of(*h)
                && !out.iter().any(|(g, _, _)| *g == f)
            {
                out.push((f, *h, *r));
            }
        }
        out
    }

    /// The region the keyboard's focus names this frame, with its whole rectangle; none when it isn't drawn or is
    /// inert now.
    pub fn focused(&self, f: Focus) -> Option<(Hit, Rect)> {
        self.focus_order()
            .into_iter()
            .find(|(g, _, _)| *g == f)
            .map(|(_, h, r)| (h, r))
    }

    /// A tip for the control whose region is `r` (shown while it is the one under the pointer).
    pub fn add_tip(&mut self, r: Rect, text: impl Into<String>) {
        self.2.push((r, text.into()));
    }

    /// The tip for the region at the point, if its top region is one that has a tip.
    pub fn tip_at(&self, x: f32, y: f32) -> Option<(Rect, &str)> {
        let (_, top) = self.at_rect(x, y)?;
        self.2
            .iter()
            .rev()
            .find(|(r, _)| *r == top && r.contains(x, y))
            .map(|(r, t)| (*r, t.as_str()))
    }

    /// The last region added since the mark `start` (`len` before a control was drawn): the control's own.
    pub fn last_from(&self, start: usize) -> Option<(Hit, Rect)> {
        self.0.get(start..).and_then(|t| t.last()).copied()
    }

    /// How many regions there are; a mark for `clip_from`.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The regions added since `start` are only where `view` is: each is cut to it, and one entirely outside it is
    /// dropped. A page that scrolls draws its controls where they would be; the part scrolled out of sight is not
    /// there to be hit. A control's tip is cut with it.
    pub fn clip_from(&mut self, start: usize, view: Rect) {
        let tail = self.0.split_off(start.min(self.0.len()));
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
            for (tip, _) in self.2.iter_mut().filter(|(tip, _)| *tip == r) {
                *tip = cut;
            }
            self.0.push((hit, cut));
        }
    }

    /// The region under the point and what it does.
    pub fn at_rect(&self, x: f32, y: f32) -> Option<(Hit, Rect)> {
        self.0.iter().rev().find(|(_, r)| r.contains(x, y)).copied()
    }

    pub fn at(&self, x: f32, y: f32) -> Option<Hit> {
        self.0
            .iter()
            .rev()
            .find(|(_, r)| r.contains(x, y))
            .map(|(h, _)| *h)
    }

    /// Every region, in drawing order.
    #[cfg(test)]
    pub fn iter(&self) -> impl Iterator<Item = (Hit, Rect)> + '_ {
        self.0.iter().copied()
    }

    /// Records a region's whole rectangle, apart from the regions: [`Hits::clip_from`] cuts those to the scrolled view,
    /// and a control whose arithmetic needs the geometry it was drawn with (the EQ handles') reads it back here.
    pub fn add_whole(&mut self, hit: Hit, r: Rect) {
        self.1.push((hit, r));
    }

    /// The rectangle [`Hits::add_whole`] recorded for `hit`.
    pub fn whole_of(&self, hit: Hit) -> Option<Rect> {
        self.1
            .iter()
            .rev()
            .find(|(h, _)| *h == hit)
            .map(|(_, r)| *r)
    }

    /// The page's live sliders and where they were drawn, in drawing order, whether or not they are in view (the
    /// regions in `self.0` are cut to the view, and a slider scrolled out of it is not there to be hit). The
    /// sidebar's comes last.
    #[cfg(test)]
    pub fn slides(&self) -> impl Iterator<Item = (Setting, Rect)> + '_ {
        self.1.iter().filter_map(|(h, r)| match h {
            Hit::Slide(s) => Some((*s, *r)),
            _ => None,
        })
    }

    /// The whole rectangle a slider region at the point was drawn in, before the view cut it: what its orientation and
    /// travel are read from. `cut` when no whole one holds the point.
    pub fn whole_slider_at(&self, hit: Hit, cut: Rect, x: f32, y: f32) -> Rect {
        self.1
            .iter()
            .rev()
            .find(|(h, r)| *h == hit && r.contains(x, y))
            .map_or(cut, |(_, r)| *r)
    }

    /// Whether the slider a focus names was drawn live this frame, in view or not.
    pub fn has_slider(&self, f: Focus) -> bool {
        self.1.iter().any(|(h, _)| Focus::of(*h) == Some(f))
    }

    pub fn rect_of(&self, hit: Hit) -> Option<Rect> {
        self.0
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
