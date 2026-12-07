//! The window: winit for the window and its events, softbuffer for the pixels, mdshared-ui for everything drawn.
//! The loop is this app's own, as mdview's and mdedit's are; the shared frame isn't built yet.
//!
//! Motion: a frame is drawn between `Animator::begin_frame` and `end_frame`; the deadline `end_frame` gives (the
//! toasts' own times and the tooltip's delay included, through `wake_at`) is what the loop waits for, and with nothing
//! moving it waits for an event, as before. See `doc/gui-plan.md`, "Motion".
//!
//! Writes: a click on a bound control, a slider's drag (taken by the pointer until release) or a dropdown's choice is
//! an intent for `desk::Desk`, which hands the worker the CLI's write for it and reconciles the read-back. Ctrl+Z
//! undoes the last single setting.

use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};

use g6_proto::effects::Effect;
use mdshared_text::Bitmap;
use mdshared_ui::anim::{Clock, SystemClock};
use mdshared_ui::clicks::{self, ClickCounter};
use mdshared_ui::colour_picker;
use mdshared_ui::cursor::{self, Cursor, CursorState};
use mdshared_ui::frost::{self, Frost};
use mdshared_ui::gfx::{Gfx, Painter, Rect};
use mdshared_ui::keys::{self, Mods};
use mdshared_ui::knob::Knob;
use mdshared_ui::menu::{Item as MenuItem, Menu};
use mdshared_ui::platform;
use mdshared_ui::scroll::SmoothScroll;
use mdshared_ui::settings::pages::Form;
use mdshared_ui::settings::{Outcome, Value};
use mdshared_ui::slider::Slider;
use mdshared_ui::tooltip::Over;
use mdshared_ui::window;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{ResizeDirection, Window, WindowId};

use mdshared_app::backdrop::Backdrop;
use mdshared_ui::corners::Corners;

use crate::cache::{self, Cached};
use crate::desk::{Desk, Phase, Toast};
use crate::dialog;
use crate::frame::{FrameIn, FrameOut, draw_frame, popup_area};
use crate::fx::{Fx, TOAST_FOR};
use crate::intent::{self, Nudge, Setting, Val};
use crate::kit::{Focus, Hit, Hits, Job};
use crate::levels::{self, LevelsHandle, MeterEvent, Meters};
use crate::model::{Conn, Model, Page};
use crate::pick::{self, ColourPick, Press};
use crate::prefs::{self, Prefs, Theme};
use crate::worker::{Cmd, Peak, ReadResult, Worker};

/// What the pointer holds a setting by.
enum Grip {
    /// A slider's thumb: the rectangle it travels in and the toolkit's slider doing the arithmetic. `dy` is how far
    /// below the thumb's centre the press was: the pointer drags the thumb by this much less. Zero for a slider; an
    /// EQ handle is taken where it stands, never jumped (see `App::grab_handle`).
    Slider {
        track: Rect,
        slider: Slider,
        dy: f32,
    },
    /// A dial: the toolkit's knob, turned by dragging up and down from where it stands.
    Knob(Knob),
}

/// The slider or dial in hand.
struct Capture {
    setting: Setting,
    grip: Grip,
}

impl Capture {
    /// The pointer moved to (`x`, `y`); `fine` is Shift, which a knob turns ten times finer by. Whether the value
    /// changed.
    fn drag(&mut self, x: f32, y: f32, fine: bool) -> bool {
        match &mut self.grip {
            Grip::Slider { track, slider, dy } => slider.drag(*track, x, y - *dy),
            Grip::Knob(k) => k.drag(x, y, fine),
        }
    }

    fn release(&mut self) {
        match &mut self.grip {
            Grip::Slider { slider, .. } => {
                slider.release();
            }
            Grip::Knob(k) => {
                k.release();
            }
        }
    }

    /// The value in hand, in the slider's own unit.
    fn value(&self) -> f32 {
        match &self.grip {
            Grip::Slider { slider, .. } => slider.value(),
            Grip::Knob(k) => k.value(),
        }
    }

    /// The value in hand, as the setting's.
    fn val(&self) -> Val {
        self.setting.val_of(self.value())
    }
}

/// How far from an EQ handle's centre a press still takes it.
const HANDLE_REACH: f32 = 14.0;

/// Whether a slider stands upright: the EQ's preamp and bands always do; any other slider follows the shape of the
/// region it was hit in (the mixer strips' faders stand, the rows' sliders lie).
fn vertical(s: Setting, r: Rect) -> bool {
    matches!(s, Setting::EqPreamp | Setting::EqBand(_)) || r.h > r.w
}

/// The toolkit's slider for a setting at the value shown.
fn slider_for(s: Setting, shown: Val, m: &crate::model::Model, vertical: bool) -> Option<Slider> {
    let (lo, hi, step) = s.range_in(m)?;
    let sl = Slider::new(lo, hi, s.unit_of(shown)).step(step);
    Some(if vertical { sl.vertical() } else { sl })
}

/// The Bass and Treble sliders' step in dB (`g6-sbc-mit-d`: SBC's move in whole dB).
const TONE_STEP_DB: f32 = 1.0;

/// The toolkit's slider for a Bass or Treble slider: its band's range, flat, in whole dB.
fn tone_slider(s: Setting, shown: Val, m: &crate::model::Model) -> Option<Slider> {
    let (lo, hi, _) = s.range_in(m)?;
    Some(Slider::new(lo, hi, s.unit_of(shown)).step(TONE_STEP_DB))
}

/// What wakes the loop from another thread (or from the toolkit's watchers).
pub enum UserEvent {
    // Boxed: a read is much larger than the motion notice, and the queue hands it over once.
    Read(Box<ReadResult>),
    /// The system's wish for less motion may have changed (`platform::watch_motion_reduced`).
    Motion,
    /// The live playback meter's thread: it opened the endpoint's meter, a reading, or no meter at all.
    Levels(MeterEvent),
    /// A test sound's thread is done: what to say.
    Job(String),
    /// A click on the notification-area icon or its menu.
    Tray(g6_osaudio::desktop::TrayEvent),
}

const WHEEL_LINE: f32 = 48.0;

/// The window's title.
const WINDOW_TITLE: &str = "SoundBlaster X G6";

/// The notification-area icon (a glyph on transparent, hand-tuned at 16 and 32 px).
const TRAY_ICON: &[u8] = include_bytes!("../assets/mdmix-tray.ico");
/// The app's icon: the window's title, the taskbar and Alt+Tab.
const APP_ICON: &[u8] = include_bytes!("../assets/mdmix.ico");

/// Adds or removes the "Start with Windows" entry, which runs this program with `--tray`. The tests write nothing.
fn set_autostart(on: bool) -> Result<(), String> {
    #[cfg(test)]
    {
        let _ = on;
        Ok(())
    }
    #[cfg(not(test))]
    {
        let cmd = if on {
            let exe = std::env::current_exe()
                .map_err(|e| format!("This program's path isn't known: {e}"))?;
            Some(g6_osaudio::desktop::autostart_command(&exe, "--tray"))
        } else {
            None
        };
        g6_osaudio::desktop::set_autostart(cmd.as_deref())
    }
}

pub fn run(page: Option<Page>, tray: bool) -> i32 {
    // One window at a time: a second start brings the first to the front and ends.
    #[cfg(windows)]
    let Some(instance) = claim_single_instance() else {
        return 0;
    };
    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(l) => l,
        Err(e) => {
            crate::log::report(&format!("no event loop: {e}"));
            return 1;
        }
    };
    let proxy = event_loop.create_proxy();
    // The system's "Animation effects" is watched from the start (on Windows a hidden window of the toolkit's hears
    // it change); a change wakes the loop, which reads it again.
    let motion = proxy.clone();
    platform::watch_motion_reduced(move || {
        let _ = motion.send_event(UserEvent::Motion);
    });
    let meter_proxy = proxy.clone();
    let job_proxy = proxy.clone();
    // The meter thread's playback peak, read by the worker for the Music lighting effect.
    let peak = Peak::default();
    let worker = Worker::start(peak.clone(), move |r| {
        let _ = proxy.send_event(UserEvent::Read(Box::new(r)));
    });
    // The meter's own thread opens the endpoint's meter when the Mixer page needs it: never the HID worker, never the
    // UI thread (see `g6_osaudio::OutputMeter`). It leaves every reading in `peak` for the Music effect.
    let levels = LevelsHandle::start(meter_proxy, peak);
    let mut prefs = Prefs::load();
    if let Some(p) = page {
        prefs.page = p;
    }
    let mut app = App::new(prefs, worker, levels, cache::load());
    app.jobs = Some(job_proxy);
    #[cfg(windows)]
    {
        app.instance = Some(instance);
    }
    app.start_hidden = app.prefs.starts_hidden(tray);
    if tray || app.prefs.tray {
        app.start_tray();
    }
    if let Some(path) = g6_device::lighting_store::lighting_store_path() {
        match g6_device::lighting_store::LightingStore::load(&path) {
            Ok(s) => app.model.saved = s,
            Err(e) => crate::log::report(&format!("the saved lighting could not be read: {e}")),
        }
    }
    // The first read starts at once, before the window exists: the window opens while it runs.
    app.ask_read(false);
    if let Err(e) = event_loop.run_app(&mut app) {
        crate::log::report(&e.to_string());
        return 1;
    }
    // A window or surface that could not be made ended the loop without an error of its own.
    i32::from(app.failed)
}

struct App {
    /// Set when the window or its surface could not be made: `run` then returns non-zero.
    failed: bool,
    prefs: Prefs,
    model: Model,
    worker: Worker,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    bmp: Bitmap,
    gfx: Gfx,
    frost: Frost,
    /// Logical px per device px's inverse: the window's scale factor.
    scale: f32,
    /// Window size in device px.
    size: (u32, u32),
    maximized: bool,
    focused: bool,
    system_dark: bool,
    page: Page,
    /// The page's scroll: the wheel and the keys move a target, the drawing follows it.
    scroll: SmoothScroll,
    max_scroll: f32,
    view: Rect,
    hits: Hits,
    pointer: Option<(f32, f32)>,
    pressed: Option<Hit>,
    /// A press that began on the open dropdown's list: only a release after one chooses an item.
    menu_down: bool,
    mods: Mods,
    /// Counts double and triple clicks.
    clicks: ClickCounter,
    /// The pointer's shape as the window last heard it.
    cursor: CursorState,
    dialog: Option<Form>,
    /// The write path: what was asked for and not read back yet, the drag's throttle, Undo.
    desk: Desk,
    /// The slider in hand, which has the pointer until it is let go.
    capture: Option<Capture>,
    /// What the keyboard has: a slider (a press on it or Tab gives it, and the arrow keys then move it) or a button
    /// of the chain (Tab gives it, Enter and Space press it). One focus for both, so the slider's key gesture ends
    /// whenever the focus moves anywhere.
    focus: Option<Focus>,
    /// The chain stage the page was opened from: the page shows the "Signal chain" button, which goes back to it.
    from_stage: Option<(Page, u8)>,
    /// The endpoint whose gear is open on the page.
    gear: Option<u8>,
    /// `hits` is the drawn page's: a page switch makes them stale until the next frame, and the keys then neither
    /// walk the Tab order nor drop a focus they can't find.
    hits_fresh: bool,
    /// The live playback meter's thread, and the ballistics of the two channels it feeds.
    levels: LevelsHandle,
    meters: Meters,
    /// The window's state as the meter decides on it: a minimised or occluded window polls no level.
    minimized: bool,
    occluded: bool,
    /// Motion: the animator and what is kept while it leaves (the toasts' texts, the tooltip's last anchor, the closed
    /// dialog, an open dropdown).
    fx: Fx,
    clock: SystemClock,
    /// When the next frame is due, as the last one said: `None` is "sleep until an event".
    deadline: Option<Instant>,
    drawn_once: bool,
    /// The effect the prefs remembered, started once the first read finds the G6 (and dropped when the user
    /// chooses an effect, a colour or the light off before that).
    resume: Option<prefs::SavedEffect>,
    /// What `store_cache` would have written.
    #[cfg(test)]
    cached_out: Option<Cached>,
    /// Where a test sound's thread says it is done (`None` in the tests: no sound is ever played there).
    jobs: Option<winit::event_loop::EventLoopProxy<UserEvent>>,
    /// A test sound is playing: another waits for it.
    sounding: bool,
    /// The notification-area icon, while it is on.
    tray: Option<g6_osaudio::desktop::Tray>,
    /// Started with `--tray`: the window stays hidden until the icon shows it.
    start_hidden: bool,
    /// The single-instance mutex this copy holds, and the record of the window a second start hands over to.
    #[cfg(windows)]
    instance: Option<mdshared_app::single_mutex::Guard>,
}

impl App {
    fn new(prefs: Prefs, worker: Worker, levels: LevelsHandle, cached: Option<Cached>) -> App {
        App {
            failed: false,
            page: prefs.page,
            resume: prefs.effect,
            #[cfg(test)]
            cached_out: None,
            prefs,
            // The last status read is on screen at once, inert, until this run's first read replaces it.
            model: cached.map_or_else(Model::starting, |c| Model::cached(c.status, c.mixer)),
            worker,
            window: None,
            surface: None,
            bmp: Bitmap::new(1, 1),
            gfx: Gfx::new(),
            frost: Frost::default(),
            scale: 1.0,
            size: (1, 1),
            maximized: false,
            focused: true,
            system_dark: platform::system_is_dark(),
            scroll: SmoothScroll::new(),
            max_scroll: 0.0,
            view: Rect::default(),
            hits: Hits::default(),
            pointer: None,
            pressed: None,
            menu_down: false,
            mods: Mods::default(),
            clicks: ClickCounter::default(),
            cursor: CursorState::new(),
            dialog: None,
            desk: Desk::default(),
            capture: None,
            focus: None,
            from_stage: None,
            gear: None,
            hits_fresh: false,
            levels,
            meters: Meters::none(),
            minimized: false,
            occluded: false,
            fx: Fx::new(),
            clock: SystemClock,
            deadline: None,
            drawn_once: false,
            jobs: None,
            sounding: false,
            tray: None,
            start_hidden: false,
            #[cfg(windows)]
            instance: None,
        }
    }

    /// Puts the icon in the notification area (once). Its clicks come back as [`UserEvent::Tray`].
    fn start_tray(&mut self) {
        if self.tray.is_some() {
            return;
        }
        let Some(proxy) = self.jobs.clone() else {
            return;
        };
        self.tray = g6_osaudio::desktop::Tray::start(TRAY_ICON, "SoundBlaster X G6", move |e| {
            let _ = proxy.send_event(UserEvent::Tray(e));
        });
        self.publish_window();
        if self.tray.is_none() {
            crate::log::report("the notification-area icon could not be made");
            // Nothing to bring a hidden window back with: show it.
            if self.start_hidden {
                self.show_window();
            }
        }
    }

    /// Tells a second start which window to reach: the icon's hidden one while it is on (its procedure takes the
    /// hand-over and shows this window, even from the tray), else this window, which the second start brings forward.
    fn publish_window(&self) {
        #[cfg(windows)]
        if let Some(g) = &self.instance {
            let h = self
                .tray
                .as_ref()
                .map(|t| t.hwnd())
                .or_else(|| self.window.as_ref().and_then(|w| hwnd(w)))
                .unwrap_or(0);
            g.publish_window(h);
        }
    }

    /// Shows the window (from the tray), in front.
    fn show_window(&mut self) {
        self.start_hidden = false;
        if let Some(w) = &self.window {
            w.set_visible(true);
            w.set_minimized(false);
            w.focus_window();
        }
        self.redraw();
    }

    /// Closing: with the icon on, the window only hides; otherwise the app ends.
    fn close_or_hide(&mut self, event_loop: &ActiveEventLoop) {
        if self.prefs.close_hides(self.tray.is_some()) {
            self.prefs.save();
            if let Some(w) = &self.window {
                w.set_visible(false);
            }
        } else {
            self.quit(event_loop);
        }
    }

    fn tray_event(&mut self, event_loop: &ActiveEventLoop, e: g6_osaudio::desktop::TrayEvent) {
        use g6_osaudio::desktop::TrayEvent as T;
        match e {
            T::Toggle => {
                let shown = self.window.as_ref().and_then(|w| w.is_visible()) == Some(true);
                if shown && !self.start_hidden {
                    if let Some(w) = &self.window {
                        w.set_visible(false);
                    }
                } else {
                    self.show_window();
                }
            }
            T::Open => self.show_window(),
            T::Output(i) => self.intent(Setting::Output, Val::Int(i64::from(i)), Phase::Click),
            T::Quit => self.quit(event_loop),
        }
    }

    fn pal(&self) -> mdshared_ui::theme::Palette {
        self.prefs.theme.palette(self.system_dark)
    }

    fn logical(&self) -> (f32, f32) {
        (
            self.size.0 as f32 / self.scale,
            self.size.1 as f32 / self.scale,
        )
    }

    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// Shows a toast: one about the same setting takes the place of that setting's own, others join the stack.
    fn say(&mut self, toast: Toast) {
        self.fx.announce(toast, Instant::now() + TOAST_FOR);
        self.redraw();
    }

    /// Reads the system's wish for less motion: at start, and when the settings may have changed.
    fn sync_motion(&mut self) {
        self.fx.anim.set_system_reduced(platform::motion_reduced());
    }

    /// Asks the worker for a status read. `user` says a person asked, so the result is announced.
    fn ask_read(&mut self, user: bool) {
        if !self.model.have_status || matches!(self.model.conn, Conn::Away(_)) {
            self.model.conn = Conn::Reading;
        }
        if !self.worker.ask(Cmd::Read { user }) {
            self.model.conn = Conn::Away("The device worker is not running.".into());
        }
        self.sync_dialog();
    }

    /// Saves the status on screen as what the next start opens on (in tests, keeps it in `cached_out`).
    fn store_cache(&mut self) {
        let c = Cached {
            status: self.model.status.clone(),
            mixer: self.model.mixer.clone(),
        };
        // No file in tests: `Prefs::path`, which the cache's path follows, is None there.
        cache::save(&c);
        #[cfg(test)]
        {
            self.cached_out = Some(c);
        }
    }

    fn read_done(&mut self, r: ReadResult) {
        // The writes of the turn are settled against its read; a read the user asked for says how it went.
        let read_ok = r.status.is_ok();
        let ended = r.effect_ended.clone();
        if let Some(t) = self.desk.reconcile(&mut self.model, r, Instant::now()) {
            self.say(t);
        }
        // An effect the worker stopped by itself (a frame failed: the G6 went away), or one whose G6 is now away,
        // is gone from the window too. The worker is told to stop whenever the window drops the effect: a read can
        // fail while the frames still go (a status query timed out), and an effect chosen while the worker was
        // reading after a failed frame would start there after this result. Then the window and the worker agree.
        let had = self.model.effect.is_some();
        if let Some(t) = effect_after_read(&mut self.model, ended) {
            self.say(t);
        }
        if had && self.model.effect.is_none() {
            self.send(Cmd::StopEffect { restore: false });
        }
        // A full status read is what the next start opens on.
        if read_ok && self.model.conn == Conn::Connected {
            self.store_cache();
            // The app found the G6: the effect that ran when it was last open starts again, once, unless the light
            // is off now (a G6 that powers up dark). Then nothing starts but the effect stays in the prefs: only a
            // static colour or Off the user chooses clears it. After the cache is saved: the light the effect turns
            // on is not a reading.
            if let Some(saved) = self.resume.take()
                && self.model.status.rgb_enabled != Some(false)
            {
                for cmd in intent::resume_cmds(&mut self.model, saved) {
                    self.send(cmd);
                }
            }
        }
        if matches!(self.model.conn, Conn::Away(_)) {
            self.capture = None;
            self.fx.pick = None;
        }
        self.sync_meter();
        self.sync_dialog();
        self.redraw();
    }

    /// A user action on a device control: the desk decides what goes to the worker, except the lighting effects,
    /// which this window streams itself.
    /// A [`Hit::Run`]: a test sound on its own thread (its end comes back as [`UserEvent::Job`]), or a change to
    /// the saved lighting, written at once.
    fn run_job(&mut self, job: Job) {
        use g6_device::lighting_store::LightingProfile;
        match job {
            Job::SpeakerTest(_) | Job::VoiceTest => {
                if self.sounding {
                    self.say(Toast::plain("A test sound is still playing."));
                    return;
                }
                let Some(proxy) = self.jobs.clone() else {
                    return;
                };
                self.sounding = true;
                let task = move || -> String {
                    let mut steps = Vec::new();
                    let r = match job {
                        Job::SpeakerTest(k) => {
                            let channel = g6_osaudio::signal::SPEAKER_BITS
                                .get(usize::from(k))
                                .map(|(_, short, _)| *short);
                            g6_osaudio::settings::speaker_test(channel, &mut |s| {
                                steps.push(s.to_string())
                            })
                        }
                        _ => g6_osaudio::settings::voice_test(3.0, &mut |s| {
                            steps.push(s.to_string())
                        }),
                    };
                    match r {
                        Ok(()) if matches!(job, Job::VoiceTest) => {
                            "Voice test done: that was your microphone as others hear it.".into()
                        }
                        Ok(()) => "Speaker test done.".into(),
                        Err(e) => e,
                    }
                };
                let spawned = std::thread::Builder::new()
                    .name("g6-test-sound".into())
                    .spawn(move || {
                        // A panic in the test still ends it: the window must not wait for it forever.
                        let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task))
                            .unwrap_or_else(|_| "The test sound stopped with an error.".into());
                        let _ = proxy.send_event(UserEvent::Job(text));
                    });
                if spawned.is_err() {
                    self.sounding = false;
                    self.say(Toast::plain("The test sound could not start."));
                } else if matches!(job, Job::VoiceTest) {
                    self.say(Toast::plain(
                        "Recording 3 s from the External Mic, then playing it back…",
                    ));
                } else {
                    self.say(Toast::plain("Playing the speaker test…"));
                }
            }
            Job::SaveSwatch | Job::RemoveSwatch => {
                self.reload_lighting();
                let Some(c) = self.model.colour else {
                    self.say(Toast::plain("Pick a colour first."));
                    return;
                };
                if job == Job::SaveSwatch {
                    self.model.saved.add_swatch(c);
                } else {
                    self.model.saved.remove_swatch(c);
                }
                self.save_lighting();
            }
            Job::SaveLighting => {
                self.reload_lighting();
                let m = &self.model;
                let n = (1..)
                    .map(|i| format!("Profile {i}"))
                    .find(|name| m.saved.profile(name).is_none())
                    .unwrap_or_default();
                let p = LightingProfile {
                    name: n.clone(),
                    on: m.status.rgb_enabled,
                    rgb: m.colour,
                    effect: m.effect.map(|e| e.name().to_string()),
                    period: m.effect.and(m.effect_period),
                    ring: m.status.ring_enabled,
                };
                match self.model.saved.save_profile(p) {
                    Ok(()) => {
                        self.save_lighting();
                        self.say(Toast::plain(format!("Saved the lighting as {n}.")));
                    }
                    Err(e) => self.say(Toast::plain(e)),
                }
            }
            Job::DeleteLighting(i) => {
                // By the name shown: the file may have changed under the window since.
                let shown = self
                    .model
                    .saved
                    .profiles
                    .get(usize::from(i))
                    .map(|p| p.name.clone());
                self.reload_lighting();
                if let Some(name) = shown {
                    self.model.saved.delete_profile(&name);
                    self.save_lighting();
                    self.say(Toast::plain(format!("Deleted {name}.")));
                }
            }
            Job::ApplyLighting(i) => {
                let Some(p) = self.model.saved.profiles.get(usize::from(i)).cloned() else {
                    return;
                };
                for (s, v) in intent::lighting_profile_intents(&p) {
                    self.intent(s, v, Phase::Click);
                }
            }
        }
    }

    /// Reads the saved lighting again before a change, so one made meanwhile (by the `g6` command, or another
    /// window) is kept rather than overwritten.
    fn reload_lighting(&mut self) {
        #[cfg(not(test))]
        if let Some(path) = g6_device::lighting_store::lighting_store_path() {
            match g6_device::lighting_store::LightingStore::load(&path) {
                Ok(s) => self.model.saved = s,
                Err(e) => self.say(Toast::plain(format!(
                    "The saved lighting could not be read: {e}"
                ))),
            }
        }
    }

    /// Writes the saved lighting to the per-user data folder.
    fn save_lighting(&mut self) {
        #[cfg(test)]
        let path: Option<std::path::PathBuf> = None;
        #[cfg(not(test))]
        let path = g6_device::lighting_store::lighting_store_path();
        if let Some(path) = path
            && let Err(e) = self.model.saved.save(&path)
        {
            self.say(Toast::plain(format!(
                "The saved lighting could not be written: {e}"
            )));
        }
    }

    fn intent(&mut self, s: Setting, v: Val, phase: Phase) {
        // An effect is not one write: the worker streams its frames, and choosing one starts or stops that stream.
        if matches!(
            s,
            Setting::Effect | Setting::EffectPeriod | Setting::MusicWheel
        ) {
            self.send_effect(s, v);
            return;
        }
        match self.desk.intent(&self.model, s, v, phase, Instant::now()) {
            Ok(cmd) => {
                // A static colour, or the light going off, stops a running effect before the desk writes. A click on
                // the colour already set writes nothing, so the effect puts that colour back itself: stopped without
                // it, the light would stay on whatever frame went last.
                let mut stops = self.effect_cmds(s, v);
                self.remember_effect(s, v);
                if cmd.is_none() && phase == Phase::Click && s == Setting::Colour {
                    for c in &mut stops {
                        if let Cmd::StopEffect { restore } = c {
                            *restore = true;
                            self.model.status.rgb_enabled = Some(true);
                        }
                    }
                }
                for c in stops {
                    self.send(c);
                }
                if let Some(cmd) = cmd {
                    self.send(cmd);
                }
                self.sync_meter();
            }
            Err(t) => self.say(t),
        }
        self.redraw();
    }

    /// The effect commands a change of `s` to `v` asks for, a new run taking the colour the window shows (a pick
    /// still pending included).
    fn effect_cmds(&mut self, s: Setting, v: Val) -> Vec<Cmd> {
        let colour = self.desk.shown(&self.model).colour;
        intent::effect_cmds_in(&mut self.model, colour, s, v)
    }

    /// The effect commands (if any) a change of `s` to `v` asks for, sent in order; a page on which the meter can
    /// run is re-evaluated, since Music needs it wherever the window is.
    fn send_effect(&mut self, s: Setting, v: Val) {
        for cmd in self.effect_cmds(s, v) {
            self.send(cmd);
        }
        self.remember_effect(s, v);
        self.sync_meter();
        self.redraw();
    }

    /// Keeps the prefs' effect as the user's last choice left it ([`intent::effect_pref_after`]); a change is saved at
    /// once, as a crash must not forget it. Called after the model took the change.
    fn remember_effect(&mut self, s: Setting, v: Val) {
        if matches!(
            s,
            Setting::Effect | Setting::EffectPeriod | Setting::Colour | Setting::Lighting
        ) {
            self.resume = None;
        }
        let colour = self.desk.shown(&self.model).colour;
        let now = intent::effect_pref_after(self.prefs.effect, &self.model, colour, s, v);
        if now != self.prefs.effect {
            self.prefs.effect = now;
            self.prefs.save();
        }
    }

    fn send(&mut self, cmd: Cmd) {
        if !self.worker.ask(cmd) {
            self.model.conn = Conn::Away("The device worker is not running.".into());
            self.desk.pending.clear();
            // No worker streams an effect any more, and Music must not keep the meter polling for it.
            self.model.effect = None;
            self.sync_meter();
        }
    }

    /// Ctrl+Z: the last single setting back to what it was, as a new write. Undoing back to a static colour stops a
    /// running effect first, as picking that colour would.
    fn undo(&mut self) {
        match self.desk.undo(&self.model, Instant::now()) {
            Ok(Some(cmd)) => {
                if let Cmd::Write(w) = &cmd {
                    self.send_effect(w.setting, w.val);
                }
                self.send(cmd);
            }
            Ok(None) => {}
            Err(t) => self.say(t),
        }
        self.redraw();
    }

    /// Takes hold of a slider at the press; the value jumps to the point unless the thumb was taken.
    fn grab(&mut self, s: Setting, r: Rect, x: f32, y: f32) {
        let shown = self.desk.shown(&self.model);
        if self.hits.is_dial(s) {
            let Some(slider) = s
                .current(&shown)
                .and_then(|v| slider_for(s, v, &shown, false))
            else {
                return;
            };
            let mut knob = crate::dial::knob_for(slider);
            if knob.press(r, x, y) {
                let v = s.val_of(knob.value());
                self.capture = Some(Capture {
                    setting: s,
                    grip: Grip::Knob(knob),
                });
                self.intent(s, v, Phase::Drag);
            }
            return;
        }
        let vertical = vertical(s, r);
        let Some(slider) = s
            .current(&shown)
            .and_then(|v| slider_for(s, v, &shown, vertical))
        else {
            return;
        };
        // The kit drew the toolkit's slider in `r`, so `r` is the rectangle its thumb travels in.
        self.take(s, r, slider, x, y, 0.0);
    }

    /// The press of a Bass or Treble slider: flat, in whole dB (`pages::TONE_BANDS`).
    fn grab_tone(&mut self, s: Setting, r: Rect, x: f32, y: f32) {
        let shown = self.desk.shown(&self.model);
        let Some(slider) = s.current(&shown).and_then(|v| tone_slider(s, v, &shown)) else {
            return;
        };
        self.take(s, r, slider, x, y, 0.0);
    }

    /// Takes hold of a band's handle on the EQ curve, when the press is within reach of it: the same capture, drag
    /// throttle and Undo as the band's slider, with the pointer's height mapped through the preamp's offset. The
    /// handle is taken where the toolkit's thumb stands, so a press never moves the band, wherever on the handle it
    /// lands and even when the preamp has pushed the handle past the plot's end (drawn clamped there); the drag then
    /// moves the band by what the pointer moved. `column` is the plot as drawn, not as the scrolled view cut it.
    fn grab_handle(&mut self, s: Setting, y: f32) {
        let Some(column) = self.hits.whole_of(Hit::Handle(s)) else {
            return;
        };
        let shown = self.desk.shown(&self.model);
        let pre = shown.status.eq_preamp_db.unwrap_or(0.0);
        let Some(v) = s.current(&shown) else { return };
        let Some(slider) = slider_for(s, v, &shown, true) else {
            return;
        };
        let at = crate::pages::handle_y(column, f64::from(s.unit_of(v)) + pre);
        if (y - at).abs() > HANDLE_REACH {
            return;
        }
        let track = crate::pages::handle_track(column, pre);
        let (cx, cy) = slider.thumb_center(track);
        self.take(s, track, slider, cx, cy, y - cy);
    }

    /// The press of a slider in `track`: it takes the pointer, and the value it lands on is sent.
    fn take(&mut self, s: Setting, track: Rect, mut slider: Slider, x: f32, y: f32, dy: f32) {
        if !slider.press(track, x, y) {
            return;
        }
        let v = s.val_of(slider.value());
        self.capture = Some(Capture {
            setting: s,
            grip: Grip::Slider { track, slider, dy },
        });
        self.intent(s, v, Phase::Drag);
    }

    /// Lets go of the slider in hand: its last value is sent.
    fn let_go(&mut self) {
        if let Some(mut c) = self.capture.take() {
            c.release();
            self.intent(c.setting, c.val(), Phase::Release);
        }
    }

    /// Opens a dropdown's choices under it, the one the G6 has ticked.
    fn open_menu(&mut self, s: Setting) {
        let Some(r) = self.hits.rect_of(Hit::Open(s)) else {
            return;
        };
        let shown = self.desk.shown(&self.model);
        let now = s.current(&shown);
        let items: Vec<MenuItem<Hit>> = s
            .options_in(&shown)
            .into_iter()
            .map(|(label, v)| MenuItem::new(Hit::Set(s, v), label).checked(now == Some(v)))
            .collect();
        self.fx.menu = Some(Menu::new(items, r.x, r.bottom() + 2.0, false));
        self.menu_down = false;
        self.redraw();
    }

    // ---- the colour picker ---------------------------------------------------------------------

    /// Opens the toolkit's colour picker on the Lighting page's Colour row, on the colour the row shows (or a mid
    /// grey when nothing has been set from here: the G6 can't be asked).
    fn open_picker(&mut self) {
        let Some(anchor) = self.hits.rect_of(Hit::Open(Setting::Colour)) else {
            return;
        };
        let original = Setting::Colour.current(&self.desk.shown(&self.model));
        let mut pk = ColourPick::open(anchor, pick::rgb_or_fallback(original), original);
        pk.place(popup_area(self.logical()));
        self.fx.pick = Some(pk);
        self.redraw();
    }

    /// Sends a colour through the desk, as a click at once, throttled while the pointer holds a marker, and with the
    /// last value always on release.
    fn write_colour(&mut self, v: Val, phase: Phase) {
        match self
            .desk
            .intent(&self.model, Setting::Colour, v, phase, Instant::now())
        {
            Ok(Some(cmd)) => {
                self.send(cmd);
                if let Some(pk) = &mut self.fx.pick {
                    pk.sent = Some(v);
                }
            }
            Ok(None) => {}
            Err(t) => self.say(t),
        }
    }

    /// Closes the colour picker. Accepting keeps the colour, sending it when the last one did not go; anything else is
    /// a cancel: the colour from before the open is written back, if something was written during this open.
    fn close_picker(&mut self, accept: bool) {
        let Some(pk) = self.fx.pick.take() else {
            return;
        };
        let in_hand = self.desk.dragging() == Some(Setting::Colour);
        let write = pick::on_close(pk.sent, pk.colour(), pk.original, accept, in_hand);
        // A drag left in hand must not send its waiting value after the fact: it would overwrite what goes now.
        self.desk.abandon(Setting::Colour);
        if let Some(v) = write {
            self.write_colour(v, if accept { Phase::Release } else { Phase::Click });
        }
        self.redraw();
    }

    /// A press with the colour picker open: it is the picker's on its card; anywhere else the picker closes as a
    /// cancel and nothing under it is pressed.
    fn picker_press(&mut self, x: f32, y: f32, clicks: u8) {
        let Some(pk) = self.fx.pick.as_mut() else {
            return;
        };
        let press = pk.press(x, y, self.mods.shift, clicks);
        let colour = match press {
            Press::Away => {
                self.close_picker(false);
                return;
            }
            Press::Colour(v) => Some(v),
            Press::Taken => None,
        };
        if let Some(v) = colour {
            // A press is the start of a drag, as a slider's press is: it goes at once, and the whole press, drag and
            // release is one step for Undo.
            self.write_colour(v, Phase::Drag);
        }
        self.redraw();
    }

    /// The pointer moved with the picker open: a held marker follows it, a selection in the hex field grows. True
    /// when the picture changed.
    fn picker_move(&mut self, x: f32, y: f32) -> bool {
        let Some(pk) = self.fx.pick.as_mut() else {
            return false;
        };
        let (redraw, colour) = pk.drag(x, y);
        if let Some(v) = colour {
            // Throttled like a dragged slider: the desk keeps the newest value and sends it when its time comes.
            self.write_colour(v, Phase::Drag);
        }
        redraw
    }

    /// The button went up over the open picker: the drag's last colour goes, whenever it was held.
    fn picker_release(&mut self) {
        let Some(pk) = self.fx.pick.as_mut() else {
            return;
        };
        let colour = pk.release();
        if let Some(v) = colour {
            self.write_colour(v, Phase::Release);
        }
        self.redraw();
    }

    /// A key with the picker open: Tab between the parts, the arrows (Shift for more), Enter accepts, Escape cancels.
    fn picker_key(&mut self, name: &keys::KeyName, typed: Option<&str>) {
        let Some(pk) = self.fx.pick.as_mut() else {
            return;
        };
        let (outcome, colour) = pk.key(name, self.mods, typed);
        if let Some(v) = colour {
            // Held keys send like a drag: at most one write per interval, the newest value last (`close_picker` and
            // the picker's accept send what was left waiting).
            self.write_colour(v, Phase::Drag);
        }
        match outcome {
            colour_picker::Outcome::Accept => self.close_picker(true),
            colour_picker::Outcome::Cancel => self.close_picker(false),
            colour_picker::Outcome::Redraw | colour_picker::Outcome::Colour => self.redraw(),
            colour_picker::Outcome::None | colour_picker::Outcome::Unused => {}
        }
    }

    /// The dialog's Device page shows the model, so it is rebuilt when the model changes.
    fn sync_dialog(&mut self) {
        if let Some(f) = &mut self.dialog {
            f.set_pages(dialog::pages(&self.prefs, &self.model));
        }
    }

    // ---- window ------------------------------------------------------------------------------

    fn sync_style(&self) {
        #[cfg(windows)]
        if let Some(w) = &self.window
            && let Some(h) = hwnd(w)
        {
            platform::style_window(h, self.pal().dark);
            mdshared_ui::corners::set_window_corners(h, self.prefs.corners);
        }
    }

    /// Asks the system for the backdrop when the setting or the focus changed.
    fn sync_frost(&mut self) {
        let want = self.prefs.backdrop;
        if !self.frost.concerns(want) {
            return;
        }
        let Some(window) = self.window.clone() else {
            return;
        };
        #[cfg(windows)]
        #[cfg(windows)]
        if let Some(h) = hwnd(&window) {
            g6_osaudio::desktop::set_window_icon(h, APP_ICON);
        }
        let mut sys = frost::WindowSystem(hwnd(&window));
        #[cfg(not(windows))]
        let mut sys = frost::BlurSystem(&window);
        let pal = self.pal();
        if self.frost.sync(want, self.focused, &pal, &mut sys) {
            self.redraw();
        }
    }

    /// Whether the meter's readings are on screen: the Mixer page of a window there for a person to see.
    fn meter_seen(&self) -> bool {
        self.page == Page::Mixer
            && self.window.is_some()
            && self.drawn_once
            && !self.minimized
            && !self.occluded
    }

    /// Starts or stops the live playback meter: it runs on the Mixer page of a window that is there for a person to
    /// see, and for as long as the Music effect runs (it follows the level on any page). Called on a page switch, a
    /// minimise/restore, an occlusion, when the effect changes, and after each frame while the window first appears;
    /// it sends nothing when the answer hasn't changed.
    fn sync_meter(&mut self) {
        // The quiet re-reads wait while an effect streams, and the one they skipped goes when it stops.
        let running = self.model.effect.is_some();
        if let Some(read) = self.desk.hold_reads(running) {
            self.send(read);
        }
        let music = self.model.effect == Some(Effect::Music);
        self.levels
            .set_wanted(levels::should_run(self.page, self.meter_seen(), music));
    }

    fn set_page(&mut self, page: Page) {
        if page != self.page {
            // The bitmap still holds the old page: the transition keeps a picture of its area before the next frame
            // draws the new one. A switch begun while one runs starts from what is on screen.
            let p = Painter::new(&mut self.bmp, &mut self.gfx, self.scale);
            self.fx.begin_page(&p, self.view);
            self.drop_focus();
            self.from_stage = None;
            self.gear = None;
            self.hits_fresh = false;
            self.page = page;
            let (content, view) = (self.max_scroll + self.view.h, self.view.h);
            self.scroll.jump_to(0.0, content, view);
            self.prefs.page = page;
            self.prefs.save();
            self.sync_meter();
        }
    }

    fn draw(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        if (self.bmp.width, self.bmp.height) != (w, h) {
            self.bmp = Bitmap::new(w, h);
        }
        let now = self.clock.now();
        self.fx.anim.begin_frame(now);
        let pal = self.pal();
        let logical = self.logical();
        let (content, view) = (self.max_scroll + self.view.h, self.view.h);
        let scroll = self
            .scroll
            .offset(&mut self.fx.anim, "scroll", content, view)
            .round();
        let hover = if self.dialog.is_some() {
            None
        } else {
            self.pointer.and_then(|(x, y)| self.hits.at(x, y))
        };
        // The pending values are drawn over the device's until their read-back comes.
        let shown = self.desk.shown(&self.model);
        let input = FrameIn {
            gear: self.gear,
            model: &shown,
            prefs: &self.prefs,
            pal,
            page: self.page,
            size: logical,
            scroll,
            maximized: self.maximized,
            hover,
            pointer: if self.dialog.is_some() {
                None
            } else {
                self.pointer
            },
            now,
            pressed: self.pressed,
            dragging: self.capture.as_ref().map(|c| c.setting),
            focus: self.focus,
            back: self.from_stage.is_some(),
            frosted: self.frost.key().is_some(),
            meters: &self.meters,
        };
        let mut p = Painter::new(&mut self.bmp, &mut self.gfx, self.scale);
        let out: FrameOut = draw_frame(&mut p, &input, self.dialog.as_mut(), &mut self.fx);
        self.frost.areas = out
            .chrome
            .iter()
            .map(|r| {
                let d = p.dev_rect(*r);
                (
                    d.0.max(0) as usize,
                    d.1.max(0) as usize,
                    d.2.max(0) as usize,
                    d.3.max(0) as usize,
                )
            })
            .collect();
        self.hits = out.hits;
        self.hits_fresh = true;
        self.settle_focus();
        // The page may have moved under a pointer that didn't: its shape follows what is under it now.
        if let Some((x, y)) = self.pointer {
            self.update_cursor(x, y);
        }
        self.max_scroll = out.max_scroll;
        self.view = out.view;
        self.present();
        if !self.drawn_once {
            self.drawn_once = true;
            // Started in the tray: the icon shows the window.
            if !self.start_hidden {
                window.set_visible(true);
            }
        }
        // The toasts' own times and the tooltip's delay ride on the animator's deadline: one wake-up serves them all.
        self.deadline = self.fx.wake();
        // The first frame makes the window visible, which is what the meter waits for.
        self.sync_meter();
    }

    fn present(&mut self) {
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let (w, h) = self.size;
        let (Some(nw), Some(nh)) = (NonZeroU32::new(w), NonZeroU32::new(h)) else {
            return;
        };
        if surface.resize(nw, nh).is_err() {
            return;
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };
        // BGRA bytes are the 0xAARRGGBB words of a little-endian machine.
        for (d, c) in buffer.iter_mut().zip(self.bmp.pixels.as_chunks::<4>().0) {
            *d = u32::from_le_bytes(*c);
        }
        if let Some(key) = self.frost.key() {
            for area in &self.frost.areas {
                frost::key_out(key, &mut buffer, w as usize, *area);
            }
        }
        let _ = buffer.present();
    }

    // ---- pointer -----------------------------------------------------------------------------

    fn edge(&self, x: f32, y: f32) -> Option<ResizeDirection> {
        if self.maximized {
            return None;
        }
        let (w, h) = self.logical();
        window::edge_at(x, y, w, h)
    }

    fn pointer_moved(&mut self, x: f32, y: f32) {
        let before = self.pointer.and_then(|(x, y)| self.hits.at_rect(x, y));
        self.pointer = Some((x, y));
        let mut changed = false;
        let fine = self.mods.shift;
        if let Some(c) = &mut self.capture {
            if c.drag(x, y, fine) {
                let (s, v) = (c.setting, c.val());
                self.intent(s, v, Phase::Drag);
            }
            return;
        }
        if self.fx.pick.is_some() {
            if self.picker_move(x, y) {
                self.redraw();
            }
            self.update_cursor(x, y);
            return;
        }
        if let Some(m) = &mut self.fx.menu {
            if m.pointer(x, y) {
                self.redraw();
            }
            self.update_cursor(x, y);
            return;
        }
        if let Some(f) = &mut self.dialog {
            changed |= f.pointer_move(x, y);
        } else {
            changed |= before != self.hits.at_rect(x, y);
            // The tip's wait counts from the pointer coming to rest, so a move on the same control starts it again
            // even when nothing drawn changed.
            let over = self.tip_over(x, y);
            changed |= self.fx.tip.hover_at(Instant::now(), over, (x, y));
        }
        self.update_cursor(x, y);
        if changed {
            self.redraw();
        }
    }

    /// The tip over the read-only control at (`x`, `y`), from the regions the last frame recorded; nothing while a
    /// dialog, a menu, the colour picker or a closing dialog has the window.
    fn tip_over(&self, x: f32, y: f32) -> Option<Over<Rect>> {
        if self.dialog.is_some()
            || self.fx.leaving.is_some()
            || self.fx.menu.is_some()
            || self.fx.pick.is_some()
        {
            return None;
        }
        crate::frame::tip_over(&self.hits, x, y)
    }

    /// The pointer's shape at (`x`, `y`): a resize edge, not-allowed over a read-only control, or the arrow. The
    /// toolkit's `cursor` picks among them and tells the window only when the shape changes.
    fn update_cursor(&mut self, x: f32, y: f32) {
        let inert = self.fx.pick.is_none()
            && self.dialog.is_none()
            && self.fx.menu.is_none()
            && matches!(self.hits.at(x, y), Some(Hit::Inert(_)));
        let shape = cursor::pick([
            cursor::of_window_edge(self.edge(x, y)),
            inert.then_some(Cursor::NotAllowed),
        ]);
        if let Some(icon) = self.cursor.set(shape)
            && let Some(w) = &self.window
        {
            w.set_cursor(icon);
        }
    }

    /// The window lost the focus: whatever the pointer had in hand is let go with no click, since winit sends no
    /// release for a press the window lost and the press left behind would act on a later release.
    /// A slider held is let go there, a colour marker too (its last colour goes, and the picker stays open without
    /// one in hand); a control, a dropdown's item and the settings dialog's press and text drag are dropped. The click
    /// count starts again, so click, Alt-Tab, back, click is not a double click.
    fn focus_lost(&mut self) {
        self.let_go();
        self.drop_focus();
        self.picker_release();
        self.pressed = None;
        self.menu_down = false;
        self.clicks.reset();
        // Another window may have set the pointer's shape meanwhile.
        self.cursor.forget();
        if let Some(f) = &mut self.dialog {
            let _ = f.cancel();
        }
    }

    /// How many presses in a row this one is (1, 2 or 3), by the system's double-click time and rectangle: the
    /// toolkit's click counter.
    fn clicks(&mut self, x: f32, y: f32) -> u8 {
        let slop = clicks::click_slop(platform::double_click_size(), self.scale);
        self.clicks.press(
            Instant::now(),
            (x, y),
            (),
            platform::double_click_time(),
            slop,
        ) as u8
    }

    fn pressed_at(&mut self, x: f32, y: f32) {
        let clicks = self.clicks(x, y);
        if let Some(f) = &mut self.dialog {
            let out = f.press(x, y, self.mods, clicks);
            self.dialog_outcome(out);
            return;
        }
        // An open dropdown takes the click: on it, the choice is made on release; beside it, it closes.
        if let Some(m) = &self.fx.menu {
            if m.contains(x, y) {
                self.menu_down = true;
            } else {
                self.fx.menu = None;
                self.redraw();
            }
            return;
        }
        // The colour picker takes the press while it is open, wherever it is.
        if self.fx.pick.is_some() {
            self.picker_press(x, y, clicks);
            return;
        }
        // A control just pressed shows no tip until the pointer has left it.
        self.fx.tip.press(self.hits.at_rect(x, y).map(|(_, r)| r));
        if let (Some(dir), Some(w)) = (self.edge(x, y), &self.window) {
            let _ = w.drag_resize_window(dir);
            return;
        }
        // Orientation and travel come from the whole slider, not the part of it the view left in sight.
        if let Some((Hit::Slide(s), cut)) = self.hits.at_rect(x, y) {
            let r = self.hits.whole_slider_at(Hit::Slide(s), cut, x, y);
            self.release_keys();
            self.focus = Some(Focus::Slide(s));
            self.grab(s, r, x, y);
            return;
        }
        if let Some((Hit::Tone(s), cut)) = self.hits.at_rect(x, y) {
            let r = self.hits.whole_slider_at(Hit::Tone(s), cut, x, y);
            self.release_keys();
            self.focus = Some(Focus::Tone(s));
            self.grab_tone(s, r, x, y);
            return;
        }
        // A press anywhere else takes the keyboard off the slider (a handle on the EQ curve is a pointer-only control).
        self.drop_focus();
        if let Some(Hit::Handle(s)) = self.hits.at(x, y) {
            self.grab_handle(s, y);
            return;
        }
        match self.hits.at(x, y) {
            Some(Hit::Drag) => {
                if clicks >= 2 {
                    if let Some(w) = &self.window {
                        window::title_double_click(w);
                    }
                } else if let Some(w) = &self.window {
                    let _ = w.drag_window();
                }
            }
            Some(hit) => {
                self.pressed = Some(hit);
                self.redraw();
            }
            None => {}
        }
    }

    /// A release at `x`, `y`. True when it asked to close the window.
    fn released_at(&mut self, x: f32, y: f32) -> bool {
        if self.capture.is_some() {
            self.let_go();
            return false;
        }
        if self.fx.pick.is_some() {
            self.picker_release();
            return false;
        }
        let pressed_on_menu = std::mem::take(&mut self.menu_down);
        let mut quit = false;
        if let Some(m) = &mut self.fx.menu {
            // Only a press that began on the list chooses: a release with no press of its own (the window lost the
            // focus in between) picks nothing.
            if pressed_on_menu && m.contains(x, y) {
                m.pointer(x, y);
                let chosen = m.chosen();
                if chosen.is_some() {
                    self.fx.menu = None;
                }
                if let Some(hit) = chosen {
                    quit = self.activate_hit(hit);
                }
                self.redraw();
            }
            return quit;
        }
        if let Some(f) = &mut self.dialog {
            let out = f.release(x, y);
            self.dialog_outcome(out);
            return false;
        }
        let pressed = self.pressed.take();
        let over = self.hits.at(x, y);
        self.redraw();
        if let (Some(a), Some(b)) = (pressed, over)
            && a == b
        {
            return self.activate_hit(a);
        }
        false
    }

    fn activate(&mut self, event_loop: &ActiveEventLoop, hit: Hit) {
        if self.activate_hit(hit) {
            self.close_or_hide(event_loop);
        }
    }

    /// Acts on a hit. True when it was the close button: the caller owns the event loop that ends the run.
    fn activate_hit(&mut self, hit: Hit) -> bool {
        if !hit.acts() {
            return false;
        }
        match hit {
            Hit::Nav(page) => self.set_page(page),
            // From a stage, the page shows the way back (the keys hand the focus over, `slider_key`).
            Hit::Stage(page, id) => {
                self.set_page(page);
                if self.page == page {
                    self.from_stage = Some((page, id));
                }
            }
            Hit::Back => {
                self.from_stage = None;
                self.set_page(Page::Chain);
            }
            Hit::Settings => self.open_dialog(0),
            Hit::Retry | Hit::Refresh => self.ask_read(true),
            Hit::Min => {
                if let Some(w) = &self.window {
                    w.set_minimized(true);
                }
            }
            Hit::Max => {
                if let Some(w) = &self.window {
                    w.set_maximized(!w.is_maximized());
                }
            }
            Hit::Close => return true,
            Hit::Theme(i) => self.apply_setting(dialog::THEME, &Value::Choice(i)),
            Hit::Backdrop(i) => self.apply_setting(dialog::BACKDROP, &Value::Choice(i)),
            Hit::Corners(i) => self.apply_setting(dialog::CORNERS, &Value::Choice(i)),
            Hit::Set(s, v) => self.intent(s, v, Phase::Click),
            Hit::Open(Setting::Colour) => self.open_picker(),
            Hit::Open(s) => self.open_menu(s),
            // A slider is taken on the press (`grab`), not on a click.
            Hit::Slide(_)
            | Hit::Tone(_)
            | Hit::Handle(_)
            | Hit::Drag
            | Hit::Inert(_)
            | Hit::Blocked => {}
            Hit::Run(job) => self.run_job(job),
            Hit::Gear(i) => self.gear = if self.gear == Some(i) { None } else { Some(i) },
            Hit::Label => {}
        }
        self.redraw();
        false
    }

    fn open_dialog(&mut self, page: usize) {
        // A settings dialog is above the picker: the picker closes (as a cancel) rather than stay under it.
        self.close_picker(false);
        self.dialog = Some(dialog::form_at(&self.prefs, &self.model, page));
        self.pressed = None;
        self.fx.menu = None;
    }

    fn dialog_outcome(&mut self, out: Outcome) {
        match out {
            Outcome::Changed { id, value } => self.apply_setting(id, &value),
            Outcome::Action(id) if id == dialog::READ => self.ask_read(true),
            // The closed form is kept while it fades out.
            Outcome::Closed => self.fx.leaving = self.dialog.take(),
            Outcome::None | Outcome::Unused | Outcome::Redraw | Outcome::Action(_) => {}
        }
        self.redraw();
    }

    /// An appearance setting changed, in the dialog or on the Settings page. App settings only: the G6 isn't
    /// touched.
    fn apply_setting(&mut self, id: u32, value: &Value) {
        let Value::Choice(i) = value else { return };
        match id {
            dialog::THEME => self.prefs.theme = Theme::from_index(*i),
            dialog::BACKDROP => self.prefs.backdrop = Backdrop::from_index(*i),
            dialog::CORNERS => self.prefs.corners = Corners::from_index(*i),
            dialog::TRAY => {
                self.prefs.tray = *i == 1;
                if self.prefs.tray {
                    self.start_tray();
                } else {
                    self.tray = None;
                    self.publish_window();
                }
                // The tray options are out of use without the icon.
                self.sync_dialog();
            }
            dialog::CLOSE_TRAY => self.prefs.close_to_tray = *i == 1,
            dialog::MIN_TRAY => self.prefs.minimize_to_tray = *i == 1,
            dialog::START_MIN => self.prefs.start_minimized = *i == 1,
            dialog::AUTOSTART => {
                if let Err(e) = set_autostart(*i == 1) {
                    self.say(Toast::plain(e));
                    return;
                }
                // What starts with Windows lives in the tray, so the icon goes on with it.
                if *i == 1 && !self.prefs.tray {
                    self.prefs.tray = true;
                    self.start_tray();
                    if let Some(f) = &mut self.dialog {
                        f.set_value(dialog::TRAY, Value::Choice(1));
                    }
                }
                self.sync_dialog();
            }
            _ => return,
        }
        if let Some(f) = &mut self.dialog {
            f.set_value(id, value.clone());
        }
        self.prefs.save();
        self.sync_style();
        self.sync_frost();
        self.redraw();
    }

    fn quit(&mut self, event_loop: &ActiveEventLoop) {
        // A minimised window reports a size of 0 or the icon's: only a normal window's size is kept, and only if it
        // is one the window can have.
        // A maximized window keeps the size and place it had before, and opens maximized again.
        if let Some(w) = &self.window
            && w.is_minimized() != Some(true)
        {
            self.prefs.maximized = w.is_maximized();
        }
        if let Some(w) = &self.window
            && !w.is_maximized()
            && w.is_minimized() != Some(true)
        {
            let s = w.inner_size().to_logical::<f64>(w.scale_factor());
            let size = (s.width.round() as u32, s.height.round() as u32);
            if size.0 >= prefs::MIN.0 && size.1 >= prefs::MIN.1 {
                self.prefs.size = Some(size);
            }
            if let Ok(p) = w.outer_position() {
                self.prefs.pos = Some((p.x, p.y));
            }
        }
        self.prefs.save();
        // The worker puts a running effect's colour back before it leaves, and the meter's thread is waited for: one
        // poll interval at most, and the endpoint is let go before the window is.
        self.worker.stop();
        self.levels.stop();
        event_loop.exit();
    }

    /// The wheel and the keys: the target moves, the page glides to it.
    fn scroll_by(&mut self, dy: f32) {
        let (content, view) = (self.max_scroll + self.view.h, self.view.h);
        if self.scroll.scroll_by(-dy, content, view) {
            self.redraw();
        }
    }

    /// A key for the slider that has the keyboard: Left/Down and Right/Up a step, PageDown/PageUp a page, Home and End
    /// the ends. Each goes through the same write path as a dragged slider (`Phase::Drag`: throttled, the newest
    /// value last, read back, undone in one step). Tab and Shift+Tab move the focus to the next slider on the page and
    /// Escape lets it go. True when the key was used. Nothing is used with Ctrl or Alt held, or while a slider is
    /// held by the pointer.
    fn slider_key(&mut self, name: Option<&keys::KeyName>, repeat: bool) -> bool {
        use keys::KeyName as K;
        let Some(name) = name else { return false };
        // A slider held by the pointer keeps the page still, as the wheel does.
        if self.capture.is_some() {
            return matches!(
                name,
                K::Left
                    | K::Right
                    | K::Up
                    | K::Down
                    | K::PageUp
                    | K::PageDown
                    | K::Home
                    | K::End
                    | K::Tab
            );
        }
        if self.mods.ctrl || self.mods.alt {
            return false;
        }
        if *name == K::Escape && self.focus.is_some() {
            self.drop_focus();
            self.redraw();
            return true;
        }
        if *name == K::Tab {
            return self.focus_next(self.mods.shift);
        }
        // A G6 that is away or being read has no slider to move: the keyboard leaves the slider.
        if self.model.conn != Conn::Connected && self.focus.and_then(Focus::slider).is_some() {
            self.focus = None;
        }
        // A button that has the keyboard: Enter and Space press it, as a click on it does, once per press (a held
        // key's repeats are swallowed, so a switch doesn't flip-flop and a stage doesn't ping-pong pages).
        if let Some(f) = self.focus.filter(|f| f.slider().is_none()) {
            if !matches!(name, K::Enter | K::Space) {
                return false;
            }
            if repeat {
                return true;
            }
            return match self.focus_hit(f) {
                Some(hit) => {
                    let stage = self.from_stage;
                    self.activate_hit(hit);
                    // Pressed by the keyboard, the focus is handed over: a stage's page has it on its back button,
                    // and back on the chain it is on that stage again. (A click leaves no focus; Tab then starts at
                    // the back button.)
                    match hit {
                        Hit::Stage(page, _) if self.page == page => {
                            self.focus = Some(Focus::Back);
                        }
                        Hit::Back => {
                            self.focus = stage.map(|(page, id)| Focus::Stage(page, id));
                        }
                        _ => {}
                    }
                    true
                }
                // Gone or gated on the drawn page: the focus goes with it. On stale hits it waits for the frame.
                None if self.hits_fresh => {
                    self.focus = None;
                    false
                }
                None => true,
            };
        }
        let Some(f) = self.focus.filter(|f| self.hits.has_slider(*f)) else {
            return false;
        };
        let Some(s) = f.slider() else { return false };
        // Bass and Treble move in whole dB, as they do under the pointer.
        let step = matches!(f, Focus::Tone(_)).then_some(TONE_STEP_DB);
        let by = match name {
            K::Left | K::Down => Nudge::Down,
            K::Right | K::Up => Nudge::Up,
            K::PageDown => Nudge::PageDown,
            K::PageUp => Nudge::PageUp,
            K::Home => Nudge::Min,
            K::End => Nudge::Max,
            _ => return false,
        };
        // From the value shown (a pending one included), so keys held down add up before the G6 answers.
        let shown = self.desk.shown(&self.model);
        if let Some(v) = s
            .current(&shown)
            .and_then(|c| s.nudged_by(&shown, c, by, step))
        {
            self.intent(s, v, Phase::Drag);
        }
        true
    }

    /// The keys' gesture ends: a slider the keys moved is sent as a release (its last value), so it is read back,
    /// settled and undoable like a drag that was let go. Nothing while the pointer holds a slider.
    fn release_keys(&mut self) {
        if self.capture.is_some() {
            return;
        }
        let Some(s) = self.focus.and_then(Focus::slider) else {
            return;
        };
        if self.desk.dragging() != Some(s) {
            return;
        }
        let (cmd, toast) = self.desk.end_gesture(&mut self.model, s, Instant::now());
        if let Some(c) = cmd {
            self.send(c);
        }
        if let Some(t) = toast {
            self.say(t);
        }
        self.redraw();
    }

    /// The keyboard leaves what it had, after a slider's key gesture is ended.
    fn drop_focus(&mut self) {
        self.release_keys();
        self.focus = None;
    }

    /// What Enter or Space on a focused button does now. A stage and the back button need no frame (they are never
    /// gated); a switch must be drawn live on the current page, and writes the opposite of the value shown now.
    fn focus_hit(&self, f: Focus) -> Option<Hit> {
        match f {
            Focus::Stage(page, id) => Some(Hit::Stage(page, id)),
            Focus::Back => self.from_stage.map(|_| Hit::Back),
            Focus::Switch(s) => {
                if !self.hits_fresh {
                    return None;
                }
                self.hits.focused(f)?;
                match s.current(&self.desk.shown(&self.model)) {
                    Some(Val::On(v)) => Some(Hit::Set(s, Val::On(!v))),
                    _ => None,
                }
            }
            Focus::Slide(_) | Focus::Tone(_) => None,
        }
    }

    /// After a frame: a button that has the keyboard and was not drawn as one that acts (gone, or gated while the G6
    /// is away or not read) loses it. A slider's focus is left to the keys, which keep its gesture's rules.
    fn settle_focus(&mut self) {
        if let Some(f) = self.focus
            && f.slider().is_none()
            && self.hits.focused(f).is_none()
        {
            self.focus = None;
        }
    }

    /// Tab: the keyboard goes to the next (Shift: previous) control of the page in drawing order (a slider, a chain
    /// stage or switch, the back button; the sidebar's slider last), scrolling it into view. False when the page has
    /// none, so Tab does nothing else.
    fn focus_next(&mut self, back: bool) -> bool {
        // The page just switched: its controls aren't drawn yet, and the old page's order is not this one's.
        if !self.hits_fresh {
            return true;
        }
        let order = self.hits.focus_order();
        if order.is_empty() {
            return false;
        }
        let at = self
            .focus
            .and_then(|f| order.iter().position(|(g, _, _)| *g == f));
        let n = order.len();
        let to = match (at, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        let (f, _, r) = order[to];
        self.release_keys();
        self.focus = Some(f);
        // The sidebar's slider is beside the page: nothing to scroll.
        if r.x >= self.view.x {
            if r.y < self.view.y {
                self.scroll_by(self.view.y - r.y + 12.0);
            } else if r.bottom() > self.view.bottom() {
                self.scroll_by(self.view.bottom() - r.bottom() - 12.0);
            }
        }
        self.redraw();
        true
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, event: &winit::event::KeyEvent) {
        if event.state != ElementState::Pressed {
            // A nudge key coming up ends the keys' gesture: the last value is sent as the release and read back.
            use keys::KeyName as K;
            let nudge_key = matches!(
                keys::key_name(&event.logical_key),
                Some(
                    K::Left
                        | K::Right
                        | K::Up
                        | K::Down
                        | K::PageUp
                        | K::PageDown
                        | K::Home
                        | K::End
                )
            );
            if nudge_key
                && self.dialog.is_none()
                && self.fx.pick.is_none()
                && self.fx.menu.is_none()
            {
                self.release_keys();
            }
            return;
        }
        let name = keys::key_name(&event.logical_key);
        if let Some(f) = &mut self.dialog {
            if let Some(name) = name {
                let out = f.key(&name, self.mods, event.text.as_deref());
                self.dialog_outcome(out);
            }
            return;
        }
        use keys::KeyName as K;
        if self.fx.pick.is_some() {
            if let Some(name) = name {
                self.picker_key(&name, event.text.as_deref());
            }
            return;
        }
        if let Some(m) = &mut self.fx.menu {
            match name {
                Some(K::Escape) => self.fx.menu = None,
                Some(K::Down) => m.step(true),
                Some(K::Up) => m.step(false),
                Some(K::Enter) => {
                    let chosen = m.chosen();
                    self.fx.menu = None;
                    if let Some(hit) = chosen {
                        self.activate(event_loop, hit);
                    }
                }
                _ => {}
            }
            self.redraw();
            return;
        }
        if self.slider_key(name.as_ref(), event.repeat) {
            return;
        }
        match (name, self.mods.ctrl) {
            (Some(K::Char('z')), true) => self.undo(),
            (Some(K::F(5)), _) | (Some(K::Char('r')), true) => self.ask_read(true),
            (Some(K::Char(',')), true) => self.open_dialog(0),
            (Some(K::Down), _) => self.scroll_by(-WHEEL_LINE / 2.0),
            (Some(K::Up), _) => self.scroll_by(WHEEL_LINE / 2.0),
            (Some(K::PageDown), _) => self.scroll_by(-self.view.h * 0.9),
            (Some(K::PageUp), _) => self.scroll_by(self.view.h * 0.9),
            (Some(K::Home), _) => self.scroll_by(f32::MAX),
            (Some(K::End), _) => self.scroll_by(f32::MIN),
            _ => {}
        }
    }
}

/// What a finished read says about the lighting effect: a G6 that went away takes the effect with it (the worker
/// stops streaming frames it can't send), and the worker may also have stopped the effect itself, with the words for
/// a toast. `None` leaves the effect as it is.
fn effect_after_read(model: &mut Model, ended: Option<String>) -> Option<Toast> {
    if matches!(model.conn, Conn::Away(_)) {
        model.effect = None;
        return None;
    }
    let msg = ended?;
    model.effect = None;
    Some(Toast::plain(msg))
}

/// Takes the single-instance mutex (`mdshared_app::single_mutex`, id [`g6_osaudio::desktop::INSTANCE_ID`]). `None`
/// when another copy runs in this session: it has been handed over to (its tray window shows its window) or
/// brought forward, and this start should end.
#[cfg(windows)]
fn claim_single_instance() -> Option<mdshared_app::single_mutex::Guard> {
    use mdshared_app::single_mutex::{self as single, Instance};
    let id = g6_osaudio::desktop::INSTANCE_ID;
    // A second try only when the first copy went away while this one waited for its window.
    for _ in 0..2 {
        let running = match single::acquire(id) {
            Instance::First(guard) => return Some(guard),
            Instance::Running(r) => r,
        };
        let Some(window) = running.wait_window(Duration::from_secs(2)) else {
            continue;
        };
        // Sent once, never again (a late answer may still be handled). Not taken (the copy has no tray icon, so
        // its published window is the winit one; or it is hung): bring its visible main window forward instead.
        if !single::send(id, window, &[]) {
            let main = running.pid().and_then(single::main_window_of);
            single::bring_forward(main.unwrap_or(window));
        }
        return None;
    }
    None
}

#[cfg(windows)]
fn hwnd(w: &Window) -> Option<isize> {
    match w.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn hwnd(w: &Window) -> Option<isize> {
    let _ = (w.window_handle().ok()?.as_raw(), RawWindowHandle::Xlib);
    None
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (w, h) = self.prefs.size.unwrap_or((1180, 780));
        let attributes = Window::default_attributes()
            .with_title(WINDOW_TITLE)
            .with_decorations(false)
            .with_visible(false)
            .with_inner_size(LogicalSize::new(f64::from(w), f64::from(h)))
            .with_min_inner_size(LogicalSize::new(
                f64::from(prefs::MIN.0),
                f64::from(prefs::MIN.1),
            ))
            .with_maximized(self.prefs.maximized);
        // The place it closed at, while that is still on a monitor (one may have been unplugged since).
        let monitors: Vec<(i32, i32, u32, u32)> = event_loop
            .available_monitors()
            .map(|m| {
                let (p, s) = (m.position(), m.size());
                (p.x, p.y, s.width, s.height)
            })
            .collect();
        let attributes = match self.prefs.place_on(&monitors) {
            Some((x, y)) => attributes.with_position(PhysicalPosition::new(x, y)),
            None => attributes,
        };
        let attributes = window::identify(attributes, "g6-gui", None);
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::WindowAttributesExtWindows;
            attributes.with_undecorated_shadow(true)
        };
        let window = match event_loop.create_window(attributes) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                crate::log::report(&format!("no window: {e}"));
                self.failed = true;
                event_loop.exit();
                return;
            }
        };
        window::created(&window);
        self.scale = window.scale_factor() as f32;
        self.maximized = window.is_maximized();
        let s: PhysicalSize<u32> = window.inner_size();
        self.size = (s.width, s.height);
        let surface = softbuffer::Context::new(window.clone())
            .and_then(|c| softbuffer::Surface::new(&c, window.clone()));
        match surface {
            Ok(s) => self.surface = Some(s),
            Err(e) => {
                crate::log::report(&format!("no surface: {e}"));
                self.failed = true;
                event_loop.exit();
                return;
            }
        }
        // Frames come as fast as the screen shows them while something moves.
        if let Some(mhz) = window
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz())
            .filter(|mhz| (24_000..=500_000).contains(mhz))
        {
            self.fx
                .anim
                .set_frame_interval(Duration::from_nanos(1_000_000_000_000 / u64::from(mhz)));
        }
        self.window = Some(window);
        self.publish_window();
        self.sync_motion();
        self.sync_style();
        self.sync_frost();
        self.draw();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Read(r) => self.read_done(*r),
            UserEvent::Tray(e) => self.tray_event(event_loop, e),
            UserEvent::Job(text) => {
                self.sounding = false;
                self.say(Toast::plain(text));
                self.redraw();
            }
            UserEvent::Motion => {
                self.sync_motion();
                self.redraw();
            }
            // A silent reading once the meters are at rest changes nothing: the window stays asleep while the thread
            // keeps polling (the plan: no fake levels, and no frames for a level that isn't moving). Readings for the
            // Music effect alone (another page, or minimised) are kept out of the picture, so they ask for no frame.
            UserEvent::Levels(e) => {
                let seen = self.meter_seen();
                if self.meters.apply(e, Instant::now()) && seen {
                    self.redraw();
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.close_or_hide(event_loop),
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(s) => {
                self.size = (s.width, s.height);
                if let Some(w) = &self.window {
                    self.maximized = w.is_maximized();
                    let was = self.minimized;
                    self.minimized = w.is_minimized() == Some(true);
                    // Minimize to tray: the window leaves the taskbar; the icon brings it back.
                    if self.minimized && !was && self.prefs.minimize_hides(self.tray.is_some()) {
                        self.prefs.save();
                        w.set_visible(false);
                    }
                }
                // A minimised window polls no level; a restored one starts again.
                self.sync_meter();
                self.redraw();
            }
            WindowEvent::Occluded(o) => {
                self.occluded = o;
                self.sync_meter();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale = scale_factor as f32;
                if let Some(w) = &self.window {
                    let s = w.inner_size();
                    self.size = (s.width, s.height);
                }
                self.redraw();
            }
            WindowEvent::ThemeChanged(t) => {
                self.system_dark = t == winit::window::Theme::Dark;
                self.sync_motion();
                self.sync_style();
                self.sync_frost();
                self.redraw();
            }
            WindowEvent::Focused(f) => {
                self.focused = f;
                if !f {
                    self.focus_lost();
                }
                if f {
                    self.sync_motion();
                }
                self.sync_frost();
                self.redraw();
            }
            WindowEvent::ModifiersChanged(m) => self.mods = Mods::from_winit(m.state()),
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer_moved(
                    position.x as f32 / self.scale,
                    position.y as f32 / self.scale,
                );
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer = None;
                // What the pointer looks like outside is not ours to know: tell the window again when it is back.
                self.cursor.forget();
                self.redraw();
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let Some((x, y)) = self.pointer else { return };
                match state {
                    ElementState::Pressed => self.pressed_at(x, y),
                    ElementState::Released => {
                        if self.released_at(x, y) {
                            self.quit(event_loop);
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * WHEEL_LINE,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / self.scale,
                };
                let (x, y) = self.pointer.unwrap_or((0.0, 0.0));
                if let Some(f) = &mut self.dialog {
                    if f.wheel(x, y, dy) {
                        self.redraw();
                    }
                } else if self.fx.pick.is_some() {
                    // The colour picker holds the page still while it is open, as its row does in the toolkit.
                } else if let Some(m) = &mut self.fx.menu {
                    // Over its list the wheel scrolls it; elsewhere the page moves and the list closes.
                    if m.contains(x, y) {
                        if m.scroll_by(-dy) {
                            self.redraw();
                        }
                    } else {
                        self.fx.menu = None;
                        self.scroll_by(dy);
                    }
                } else if self.capture.is_none() {
                    self.scroll_by(dy);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => self.key(event_loop, &event),
            _ => {}
        }
    }

    /// The wait for a frame ended: draw it.
    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::ResumeTimeReached { .. } = cause {
            self.redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        // A dragged slider's value that waited out the throttle goes now.
        if let Some(cmd) = self.desk.tick(&self.model, now) {
            self.send(cmd);
            self.redraw();
        }
        // A write the G6 didn't answer for is asked again, at 1 s, 3 s and 7 s; at 8 s the desk gives up and says so.
        if let Some(t) = self.desk.take_notice() {
            self.say(t);
            self.redraw();
        }
        if let Some(cmd) = self.desk.follow_up(now) {
            self.send(cmd);
            self.redraw();
        }
        if let Some(t) = self.desk.timed_out(&mut self.model, now) {
            self.sync_dialog();
            self.say(t);
        }
        // Whichever toast's time is up goes, and its exit plays from the next frame.
        if self.fx.toasts.tick(now) {
            self.redraw();
        }
        // Something moving or a timer: wake for it. Nothing: sleep until an event, using no CPU. The meter's fall is
        // only worth a frame where its strips are on screen: Music's readings elsewhere go to the worker alone.
        let meter_wake = if self.meter_seen() {
            self.meters.next_wake(now, levels::POLL)
        } else {
            None
        };
        let due = [
            self.deadline,
            self.desk.due(),
            self.desk.settle_due(),
            self.fx.toasts.deadline(),
            self.fx.tip.deadline(),
            meter_wake,
        ]
        .into_iter()
        .flatten()
        .min();
        match due {
            Some(at) => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
