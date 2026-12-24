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
//!
//! This file has the window's state ([`App`]), its drawing and presenting, and the event loop. What the events do is
//! in files of their own, each a part of `impl App`: [`pointer`] (presses, drags, the menu and the picker),
//! [`keyboard`] (Tab, the arrow keys, shortcuts), [`device`] (reads, writes, jobs), [`profiles`] (settings profiles
//! saved and loaded), [`settings`] (the dialog) and [`tray`] (the notification-area icon and the one-instance
//! hand-over).

use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::atomic::Ordering::SeqCst;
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
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{ResizeDirection, Window, WindowId};

use mdshared_app::backdrop::Backdrop;
use mdshared_ui::corners::Corners;

use crate::cache::{self, Cached};
use crate::desk::{Desk, Phase, Toast};
use crate::dialog;
#[cfg(test)]
use crate::frame::draw_frame;
use crate::frame::{FrameIn, FrameOut, popup_area};
use crate::fx::{Fx, TOAST_FOR};
use crate::intent::{self, Nudge, Setting, Val};
use crate::kit::{Focus, Hit, Hits, Job, Place, Stop, Zone};
use crate::levels::{self, LevelsHandle, MeterEvent, Meters};
use crate::model::{Conn, Model, Page};
use crate::pick::{self, ColourPick, Press};
use crate::prefs::{self, Prefs, Theme};
use crate::worker::{Cmd, Peak, ReadResult, Worker};

#[cfg(windows)]
mod access;
mod device;
mod keyboard;
mod notifications;
mod pointer;
mod profiles;
mod scrollbar;
mod settings;
#[cfg(target_os = "linux")]
mod shadow;
mod tray;
mod updates;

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
pub(crate) const TONE_STEP_DB: f32 = 1.0;

/// The toolkit's slider for a Bass or Treble slider: its band's range, flat, in whole dB.
fn tone_slider(s: Setting, shown: Val, m: &crate::model::Model) -> Option<Slider> {
    let (lo, hi, _) = s.range_in(m)?;
    Some(Slider::new(lo, hi, s.unit_of(shown)).step(TONE_STEP_DB))
}

/// What wakes the loop from another thread (or from the toolkit's watchers).
pub enum UserEvent {
    Update(Box<updates::Event>),
    #[cfg(windows)]
    Access(accesskit_winit::Event),
    // Boxed: a read is much larger than the motion notice, and the queue hands it over once.
    Read(Box<ReadResult>),
    /// The system's wish for less motion may have changed (`platform::watch_motion_reduced`).
    Motion,
    /// A click on an active desktop notification.
    NoticeClicked(std::sync::Weak<()>),
    /// The live playback meter's thread: it opened the endpoint's meter, a reading, or no meter at all.
    Levels(MeterEvent),
    /// A test sound's thread is done: what to say.
    Job(String),
    /// The file chooser of a profile's Save… or Load… closed: the file chosen, or `None`.
    ProfileChosen(Option<std::path::PathBuf>),
    /// A click on the notification-area icon or its menu, or the icon entering the notification area.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    Tray(g6_osaudio::desktop::TrayEvent),
    /// The grace period of a hidden start is over (on Linux also of an icon that went away while the window was
    /// hidden): without the icon in the tray, the window shows.
    TrayGrace,
    /// macOS and Linux: the menu-bar item or the tray icon has clicks or a menu choice waiting
    /// (`mdshared_ui::tray::Tray::events`).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    MenuBar,
    /// Linux on Wayland: the window was let go to hide it (winit can't hide a Wayland window); make it again.
    #[cfg(target_os = "linux")]
    Reshow,
    /// Linux on Wayland: the window quitting let go is off the screen; the rest of it follows ([`App::quit`]).
    #[cfg(target_os = "linux")]
    Quit,
    /// macOS: the app was opened again while it runs (its Dock icon, Finder): the window shows.
    #[cfg(target_os = "macos")]
    Reopen,
    /// macOS: the start at sign-in entry, asked for after so many clicks on its row (`App::ask_autostart`).
    #[cfg(target_os = "macos")]
    #[cfg_attr(test, allow(dead_code))]
    Autostart(u64, crate::autostart::Answer),
    /// macOS and Linux: a second start of the app handed over (what it wants is in `App::handovers`), then ended.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    HandOver,
}

const WHEEL_LINE: f32 = 48.0;

/// The window's title.
const WINDOW_TITLE: &str = crate::APP_NAME;

/// The notification-area icon (a glyph on transparent, hand-tuned at 16 and 32 px). macOS has its own template glyph
/// (`tray::menu_bar`).
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const TRAY_ICON: &[u8] = include_bytes!("../../assets/mdmix-tray.ico");
/// The app's icon: the window's title, the taskbar and Alt+Tab.
#[cfg(windows)]
const APP_ICON: &[u8] = include_bytes!("../../assets/mdmix.ico");

/// Linux: the app id the window is identified with (Wayland's app id, X11's `WM_CLASS`), which is also the name of
/// its launcher entry and icon.
const APP_ID: &str = "g6-gui";

/// Linux: the app's icon at 256 px (from `assets/mdmix-icon-1024.png`): X11's window icon, and the launcher's.
#[cfg(target_os = "linux")]
const APP_PNG: &[u8] = include_bytes!("../../assets/linux/g6-gui.png");

/// Linux: the launcher entry the desktop finds the window's icon through (`g6_osaudio::desktop::xdg::launcher`).
#[cfg(target_os = "linux")]
pub const LAUNCHER: g6_osaudio::desktop::xdg::launcher::Spec =
    g6_osaudio::desktop::xdg::launcher::Spec {
        name: APP_ID,
        display_name: "mdmix",
        comment: "Sound BlasterX G6 control panel",
        categories: &["AudioVideo", "Audio", "Mixer"],
        icon_png: APP_PNG,
        version: env!("CARGO_PKG_VERSION"),
    };

pub fn run(page: Option<Page>, tray: bool, restarted: bool) -> i32 {
    // Linux: the launcher entry and icon, so the taskbar shows the app's icon (written when missing or out of date).
    #[cfg(target_os = "linux")]
    if let Ok(exe) = crate::program_path() {
        g6_osaudio::desktop::xdg::launcher::ensure(LAUNCHER, exe, crate::log::append);
    }
    // One window at a time: a second start brings the first to the front and ends.
    #[cfg(windows)]
    let Some(instance) = claim_single_instance(restarted) else {
        return 0;
    };
    // Held until the loop has ended and the device worker with it (`OneCopy::let_go`).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let Ok(mut instance) = claim_single_instance(tray, restarted) else {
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
    // Every start that ended because this copy is here is counted as it does, so one this copy then never came to
    // (it was quitting) is known at the end (`App::tear_down`).
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // A second start asks this one to show its window: the loop is woken and takes the asking from here.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let handovers = instance.guard.as_mut().and_then(|guard| {
        let (second, asked) = (proxy.clone(), asked.clone());
        guard
            .listen(move || {
                asked.fetch_add(1, SeqCst);
                let _ = second.send_event(UserEvent::HandOver);
            })
            .map_err(|e| crate::log::report(&format!("a second start can't show this window: {e}")))
            .ok()
    });
    // A click on the Dock icon (or opening the bundle again) shows a window hidden in the menu bar.
    #[cfg(target_os = "macos")]
    {
        let (reopen, asked) = (proxy.clone(), asked.clone());
        mdshared_ui::open_documents::on_reopen(move || {
            asked.fetch_add(1, SeqCst);
            let _ = reopen.send_event(UserEvent::Reopen);
        });
    }
    let meter_proxy = proxy.clone();
    let job_proxy = proxy.clone();
    // The meter thread's playback peak, read by the worker for the Music lighting effect.
    let peak = Peak::default();
    // The meter's own thread opens the endpoint's meter when the Mixer page needs it: never the HID worker, never the
    // UI thread (see `g6_osaudio::OutputMeter`). It leaves every reading in `peak` for the Music effect.
    let levels = LevelsHandle::start(meter_proxy, peak.clone());
    let mut prefs = Prefs::load();
    if let Some(p) = page {
        prefs.page = p;
    }
    let worker = launch_device_worker(peak.clone(), proxy);
    let mut app = App::new(prefs, worker, levels, cache::load());
    app.update_peak = peak;
    app.jobs = Some(job_proxy);
    app.asked = asked;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        app.handovers = handovers;
    }
    #[cfg(windows)]
    {
        app.instance = Some(instance);
    }
    #[cfg(target_os = "macos")]
    {
        app.bundled = std::env::current_exe().is_ok_and(|exe| tray::in_app_bundle(&exe));
        // Only an app bundle can open at login.
        app.model.os.autostart = app.bundled;
    }
    app.start_hidden = starts_hidden(&app.prefs, tray, restarted) && app.may_hide();
    // On macOS the menu-bar item is made on the running loop's thread (AppKit's rule), when the window is.
    if tray || app.prefs.tray {
        if cfg!(target_os = "macos") {
            app.tray_at_start = true;
        } else {
            app.start_tray();
        }
    }
    if let Some(path) = g6_device::lighting_store::lighting_store_path() {
        match g6_device::lighting_store::LightingStore::load(&path) {
            Ok(s) => app.model.saved = s,
            Err(e) => crate::log::report(&format!("the saved lighting could not be read: {e}")),
        }
    }
    // The first read starts at once, before the window exists: the window opens while it runs.
    #[cfg(windows)]
    let owns_instance = app
        .instance
        .as_ref()
        .is_some_and(mdshared_app::single_mutex::Guard::held);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let owns_instance = instance.guard.is_some();
    app.start_updates(owns_instance);
    app.ask_read(false);
    let ended = event_loop.run_app(&mut app);
    // A start waiting for this copy to go may run from here on.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    instance.let_go(app.device_idle);
    #[cfg(windows)]
    if !app.device_idle {
        std::mem::forget(app.instance.take());
    }
    if let Err(e) = ended {
        crate::log::report(&e.to_string());
        return 1;
    }
    // A window or surface that could not be made ended the loop without an error of its own.
    let failed = app.failed;
    let restart = app.restart.take();
    drop(app);
    if let Some((target, hidden)) = restart {
        let mut command = mdshared_app::relaunch::command(&target);
        if hidden {
            command.arg("--tray");
        }
        #[cfg(target_os = "macos")]
        let launched = command.status().and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err(std::io::Error::other(format!("open exited with {status}")))
            }
        });
        #[cfg(not(target_os = "macos"))]
        let launched = command.spawn().map(|_| ());
        if let Err(error) = launched {
            crate::log::report(&format!(
                "Update installed. Open mdmix again to start it: {error}"
            ));
            return 1;
        }
    }
    i32::from(failed)
}

fn launch_device_worker(peak: Peak, proxy: EventLoopProxy<UserEvent>) -> Worker {
    Worker::start(peak, move |r| {
        let _ = proxy.send_event(UserEvent::Read(Box::new(r)));
    })
}

fn start_device_worker(prefs: &Prefs, spawn: impl FnOnce() -> Worker) -> Worker {
    let worker = spawn();
    worker.mute_switches(prefs.mute_switch);
    worker.notifications(prefs.notifications && crate::os::Os::HERE.notifications);
    worker
}

struct App {
    updates: crate::update::State,
    update_app: mdshared_app::updater::App,
    installation: Result<crate::update::Installation, &'static str>,
    updates_initialized: bool,
    check_after_init: bool,
    downloaded_update: Option<crate::update::Payload>,
    drain_deadline: Option<Instant>,
    update_swap: Option<std::thread::JoinHandle<()>>,
    update_pause_said: bool,
    restart: Option<(std::path::PathBuf, bool)>,
    update_peak: Peak,
    /// Set when the window or its surface could not be made: `run` then returns non-zero.
    failed: bool,
    prefs: Prefs,
    model: Model,
    worker: Worker,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    /// Linux: the window's drop shadow and rounded corners, `None` where there is none ([`shadow`]).
    #[cfg(target_os = "linux")]
    shadow: Option<mdshared_ui::shadow::Shadow>,
    /// Linux: the window's surface in device px, which on the shadow's client route is the content (`size`) with the
    /// margin round it.
    #[cfg(target_os = "linux")]
    surface_size: (u32, u32),
    /// Linux: the window was made transparent for a client route, so its content is written with alpha 0xFF even if
    /// no shadow was attached after.
    #[cfg(target_os = "linux")]
    transparent: bool,
    /// Linux on Wayland: the window was let go to hide it (`tray::let_window_go`); showing makes it again.
    #[cfg(target_os = "linux")]
    let_go: bool,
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
    notices: crate::notices::Notices,
    notification_delivery: notifications::Delivery,
    #[cfg(test)]
    notices_sent: Vec<crate::notices::Notice>,
    /// The slider in hand, which has the pointer until it is let go.
    capture: Option<Capture>,
    /// What the keyboard has: a slider (a press on it or Tab gives it, and the arrow keys then move it) or any other
    /// control (Tab gives it; Enter and Space press a button, the arrow keys change a choice). One focus for all, so
    /// the slider's key gesture ends whenever the focus moves anywhere.
    focus: Option<Focus>,
    /// The focus was taken with the pointer (a slider pressed), not with a key: it is let go when the window loses its
    /// own focus, where one taken with Tab is kept.
    by_pointer: bool,
    /// Where the keyboard is or was last, or what the pointer pressed last: Tab goes on from there.
    place: Option<Place>,
    /// The control at `place` had the keyboard and went out of use under it: it gets it back when it is live again.
    lost: bool,
    /// Keys that were down already when the window got the focus: their next press is not a new one (X11 reports the
    /// first repeat as a press).
    held_over: Vec<keys::KeyName>,
    key_origins: Vec<(keys::KeyName, keyboard::KeyOrigin)>,
    /// The key that closed a menu: its repeats do nothing more until it comes up or another is pressed.
    spent: Option<keys::KeyName>,
    /// The key that moves the focused slider, pressed last of those held: the gesture ends when it comes up, not when an
    /// earlier one does.
    nudging: Option<keys::KeyName>,
    /// The Windows key (Super) is held. The toolkit's `Mods` leaves it out; on a Mac it is Command, its `ctrl`.
    logo: bool,
    /// What had the keyboard when the settings dialog opened: it has it again when a key closes the dialog.
    dialog_from: Option<Focus>,
    /// How many frames were asked for, for the tests, which have no window.
    #[cfg(test)]
    redraws: std::cell::Cell<u32>,
    #[cfg(test)]
    test_now: Instant,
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
    /// What to say once the window is in sight again.
    kept: Option<String>,
    /// Hidden into the tray or menu bar (closed or minimised to it): a window nobody can see polls no level either.
    hidden: bool,
    /// Motion: the animator and what is kept while it leaves (the toasts' texts, the tooltip's last anchor, the closed
    /// dialog, an open dropdown).
    fx: Fx,
    clock: SystemClock,
    /// When the next frame is due, as the last one said: `None` is "sleep until an event".
    deadline: Option<Instant>,
    settings_read_warning: bool,
    drawn_once: bool,
    /// The effect the prefs remembered, started once the first read finds the G6 (and dropped when the user
    /// chooses an effect, a colour or the light off before that).
    resume: Option<prefs::SavedEffect>,
    /// What `store_cache` would have written.
    #[cfg(test)]
    cached_out: Option<Cached>,
    /// Where a test sound's thread says it is done (`None` in the tests: no sound is ever played there).
    jobs: Option<EventLoopProxy<UserEvent>>,
    #[cfg(windows)]
    access: access::WindowAccess,
    /// A test sound is playing: another waits for it.
    sounding: bool,
    /// A profile's file chooser is open: for which button, and since when.
    choosing: Option<(crate::intent::ProfileFile, Instant)>,
    /// The sound playing is the speaker test, which a second press of a speaker test stops.
    speaker_testing: bool,
    /// Asks the running speaker test to stop; a fresh flag for each test.
    sound_stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The notification-area icon, while it is on.
    tray: Option<tray::TrayIcon>,
    /// The icon is to be made once the loop runs (macOS).
    tray_at_start: bool,
    /// macOS: this copy runs from an app bundle, so the window may hide into the menu bar (`tray::in_app_bundle`).
    #[cfg(target_os = "macos")]
    bundled: bool,
    /// macOS: the window was shown from the menu bar and asks for the focus until it has it (`App::refocus`).
    #[cfg(target_os = "macos")]
    want_focus: bool,
    /// Linux: Quit was asked for. On Wayland the loop comes round once more before the app's ending runs; nothing shows
    /// the window again then, and a second start is left to the ending ([`App::refuse_starts`]).
    #[cfg(target_os = "linux")]
    quitting: bool,
    /// The app's ending ran (`App::tear_down`): it runs once.
    torn_down: bool,
    /// Started with `--tray`: the window stays hidden until the icon shows it.
    start_hidden: bool,
    /// The single-instance mutex this copy holds, and the record of the window a second start hands over to.
    #[cfg(windows)]
    instance: Option<mdshared_app::single_mutex::Guard>,
    /// macOS and Linux: what second starts ask ([`UserEvent::HandOver`] says one waits).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    handovers: Option<std::sync::mpsc::Receiver<Vec<std::ffi::OsString>>>,
    /// The device worker has ended, so another copy may have the G6. Until then the instance lock is kept, past the end
    /// of `run` if need be: it goes with the process, and the worker's thread with it.
    device_idle: bool,
    /// Linux: the token the next window is made with, from the start that asked for it.
    #[cfg(target_os = "linux")]
    activation: Option<String>,
    /// A [`UserEvent::TrayGrace`] is on its way.
    tray_grace: bool,
    /// Until when the icon may be missing before a hidden window shows; `None` while it is there.
    grace_until: Option<Instant>,
    /// The starts that ended because this copy runs, counted as they were accepted, on whichever thread that was, and
    /// the ones of them this window has come to.
    asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    answered: usize,
    /// The app is started again as this copy ends ([`App::tear_down`]); true: hidden, as with `--tray`.
    start_again: Option<bool>,
    /// The clicks made on the start at sign-in row: an answer asked for before the last one is out of date.
    autostart_clicks: u64,
    /// macOS: the thread that asks the system for that entry, once it was needed.
    #[cfg(any(target_os = "macos", test))]
    autostart_asks: Option<crate::autostart::Asks>,
}

fn starts_hidden(prefs: &Prefs, tray: bool, restarted: bool) -> bool {
    if restarted {
        tray
    } else {
        prefs.starts_hidden(tray)
    }
}

impl App {
    fn new(prefs: Prefs, worker: Worker, levels: LevelsHandle, cached: Option<Cached>) -> App {
        let worker = start_device_worker(&prefs, || worker);
        App {
            updates: crate::update::State::new(Instant::now()),
            update_app: crate::update::APP,
            installation: Err("This copy needs a manual update."),
            updates_initialized: false,
            check_after_init: false,
            downloaded_update: None,
            drain_deadline: None,
            update_swap: None,
            update_pause_said: false,
            restart: None,
            update_peak: Peak::default(),
            failed: false,
            page: prefs.page,
            resume: prefs.effect,
            settings_read_warning: prefs.read_failed,
            #[cfg(test)]
            cached_out: None,
            prefs,
            // The last status read is on screen at once, inert, until this run's first read replaces it.
            model: cached.map_or_else(Model::starting, |c| Model::cached(c.status, c.mixer)),
            worker,
            notices: Default::default(),
            notification_delivery: Default::default(),
            #[cfg(test)]
            notices_sent: Vec::new(),
            window: None,
            surface: None,
            #[cfg(target_os = "linux")]
            shadow: None,
            #[cfg(target_os = "linux")]
            surface_size: (0, 0),
            #[cfg(target_os = "linux")]
            transparent: false,
            #[cfg(target_os = "linux")]
            let_go: false,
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
            by_pointer: false,
            place: None,
            lost: false,
            held_over: Vec::new(),
            key_origins: Vec::new(),
            spent: None,
            nudging: None,
            logo: false,
            dialog_from: None,
            #[cfg(test)]
            redraws: Default::default(),
            #[cfg(test)]
            test_now: Instant::now(),
            from_stage: None,
            gear: None,
            hits_fresh: false,
            levels,
            meters: Meters::none(),
            minimized: false,
            kept: None,
            hidden: false,
            occluded: false,
            fx: Fx::new(),
            clock: SystemClock,
            deadline: None,
            drawn_once: false,
            jobs: None,
            #[cfg(windows)]
            access: access::WindowAccess::default(),
            sounding: false,
            choosing: None,
            speaker_testing: false,
            sound_stop: Default::default(),
            tray: None,
            tray_at_start: false,
            #[cfg(target_os = "macos")]
            bundled: false,
            #[cfg(target_os = "macos")]
            want_focus: false,
            #[cfg(target_os = "linux")]
            quitting: false,
            torn_down: false,
            start_hidden: false,
            #[cfg(windows)]
            instance: None,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            handovers: None,
            device_idle: false,
            #[cfg(target_os = "linux")]
            activation: None,
            tray_grace: false,
            grace_until: None,
            asked: Default::default(),
            answered: 0,
            start_again: None,
            autostart_clicks: 0,
            #[cfg(any(target_os = "macos", test))]
            autostart_asks: None,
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
        #[cfg(windows)]
        self.access.dirty.set(true);
        self.repaint();
    }

    fn timer_redraw(&self, cause: StartCause) {
        if let StartCause::ResumeTimeReached { .. } = cause {
            self.repaint();
        }
    }

    fn repaint(&self) {
        #[cfg(test)]
        self.redraws.set(self.redraws.get() + 1);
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

    /// Linux: brings the shadow in line with the window's scale and focus (KWin's tiles are drawn again for a new
    /// scale or focus look). Every caller redraws after it.
    #[cfg(target_os = "linux")]
    fn sync_shadow(&mut self) {
        if let (Some(s), Some(w)) = (self.shadow.as_mut(), self.window.as_ref()) {
            s.update(w, w.scale_factor(), self.focused);
        }
        // the margin may have changed with it: the content's size follows
        let surface = self.surface_size;
        self.size = shadow::content_size(self.margin(), surface);
    }

    /// Whether the window manager holds the window to a size of its own (a half or a quarter of the screen), as the
    /// shadow's route on Linux can tell; false elsewhere.
    fn tiled(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.shadow.as_ref().is_some_and(|s| s.tiled())
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Linux: the shadow's margin in force, device px (0 without one, or maximized, fullscreen or tiled).
    #[cfg(target_os = "linux")]
    fn margin(&self) -> u32 {
        shadow::margin(self.shadow.as_ref())
    }

    /// Takes the window's surface size (what winit reports): the content (`size`, what is drawn) is that less the
    /// shadow's margin on Linux, the surface itself elsewhere.
    fn set_surface_size(&mut self, s: PhysicalSize<u32>) {
        #[cfg(target_os = "linux")]
        {
            self.surface_size = (s.width, s.height);
            self.size = shadow::content_size(self.margin(), self.surface_size);
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.size = (s.width, s.height);
        }
    }

    /// Asks the system for the backdrop when the setting or the focus changed. Linux asks for none: the chrome stays
    /// flat whatever the settings file says, and only the shadow's alpha is kept in step.
    #[cfg(target_os = "linux")]
    fn sync_frost(&mut self) {
        self.sync_alpha();
    }

    /// Asks the system for the backdrop when the setting or the focus changed.
    #[cfg(not(target_os = "linux"))]
    fn sync_frost(&mut self) {
        // Where the system can't show it the chrome stays flat whatever the setting.
        let want = if self.model.os.backdrop {
            self.prefs.backdrop
        } else {
            mdshared_app::backdrop::Backdrop::Off
        };
        if !self.frost.concerns(want) {
            return;
        }
        let Some(window) = self.window.clone() else {
            return;
        };
        #[cfg(windows)]
        if let Some(h) = hwnd(&window) {
            g6_osaudio::desktop::set_window_icon(h, APP_ICON);
        }
        #[cfg(windows)]
        let mut sys = frost::WindowSystem(hwnd(&window));
        #[cfg(not(windows))]
        let mut sys = frost::BlurSystem(&window);
        let pal = self.pal();
        let changed = self.frost.sync(want, self.focused, &pal, &mut sys);
        if changed {
            self.redraw();
        }
    }

    /// Whether a backdrop shows through the chrome now: Mica or Acrylic chosen, the system can show it (not on Linux,
    /// nor with its transparency effects off, in high contrast or on battery saver) and the window has the focus. The
    /// open list of a dropdown is frosted with it.
    fn frosted(&self) -> bool {
        self.frost.key().is_some()
    }

    /// Linux: the window's pixels carry premultiplied alpha while the shadow's client margin is round it (the patched
    /// softbuffer's call, as mdview makes it). Nothing elsewhere.
    fn sync_alpha(&mut self) {
        #[cfg(all(target_os = "linux", feature = "client-margin"))]
        {
            let alpha = self.shadow.as_ref().is_some_and(|s| s.wants_alpha());
            if let Some(surface) = self.surface.as_mut() {
                surface.set_premultiplied_alpha(alpha);
            }
        }
    }

    /// Whether the meter's readings are on screen: the Mixer page of a window there for a person to see.
    fn meter_seen(&self) -> bool {
        self.page == Page::Mixer && self.window.is_some() && self.on_screen()
    }

    /// Whether nobody can see the window: hidden in the tray, minimised or covered.
    fn out_of_sight(&self) -> bool {
        self.minimized || self.occluded || self.hidden || self.start_hidden
    }

    /// Whether a window there would be on screen: drawn, and neither minimised, covered nor hidden in the tray.
    fn on_screen(&self) -> bool {
        self.drawn_once && !self.out_of_sight()
    }

    /// Starts or stops the live playback meter: it runs on the Mixer page of a window that is there for a person to
    /// see, and for as long as the Music effect runs (it follows the level on any page). Called on a page switch, a
    /// minimise/restore, an occlusion, a hide into the tray and a show from it, when the effect changes, and after each frame while the window first appears;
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
            // A bar in hand was the old page's.
            self.fx.bar.cancel();
            // Tab goes on from the page's entry in the sidebar: to the page's first control.
            self.place = Some(Place::nav(page));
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
        if self.settings_read_warning && !self.hidden && !self.start_hidden {
            self.settings_read_warning = false;
            self.say(Toast::plain(
                "Could not open your settings. Changes made this time will not be saved.",
            ));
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
        // A scrollbar in hand has the pointer: nothing it passes over lights up or shows its tip.
        let pointer = self
            .pointer
            .filter(|_| self.dialog.is_none() && self.fx.bar.held().is_none());
        let hover = pointer.and_then(|(x, y)| self.hits.at(x, y));
        // The pending values are drawn over the device's until their read-back comes.
        let shown = self.desk.shown(&self.model);
        let update_bar =
            crate::update::view::bar(&self.updates, self.installation.as_ref().err().copied());
        let input = FrameIn {
            update: update_bar.as_ref(),
            gear: self.gear,
            model: &shown,
            pal,
            page: self.page,
            size: logical,
            scroll,
            maximized: self.maximized,
            hover,
            pointer,
            now,
            pressed: self.pressed,
            dragging: self.capture.as_ref().map(|c| c.setting),
            focus: self.ringed(),
            back: self.from_stage.is_some(),
            frosted: self.frosted(),
            meters: &self.meters,
        };
        let mut p = Painter::new(&mut self.bmp, &mut self.gfx, self.scale);
        #[cfg(windows)]
        let refresh_access = self.access.active
            && (self.access.dirty.get() || self.access.last_scroll != Some(scroll));
        let hits = Hits::default();
        #[cfg(windows)]
        let hits = if refresh_access {
            access::recording_hits()
        } else {
            hits
        };
        let out: FrameOut = crate::frame::draw_frame_with_hits(
            &mut p,
            &input,
            self.dialog.as_mut(),
            &mut self.fx,
            hits,
        );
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
        if out.menu_closed {
            self.menu_down = false;
            self.focus_back();
        }
        self.settle_focus();
        // The page may have moved under a pointer that didn't: its shape follows what is under it now.
        if let Some((x, y)) = self.pointer {
            self.update_cursor(x, y);
        }
        self.max_scroll = out.max_scroll;
        self.view = out.view;
        self.present();
        #[cfg(windows)]
        if refresh_access {
            self.access.last_scroll = Some(scroll);
            self.update_access(&shown);
        }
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
        #[cfg(target_os = "linux")]
        if self.margin() > 0 || self.transparent {
            self.present_inset();
            return;
        }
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

    /// Linux, the shadow's client route: the surface is the content with the margin round it. The content goes to
    /// `content_origin` with alpha 0xFF, then the shadow paints the margin (when it may be stale) and cuts the
    /// rounded corners (the toolkit's docs/LINUX.md, checklist 2, 3 and 5).
    #[cfg(target_os = "linux")]
    fn present_inset(&mut self) {
        let m = self.margin();
        let (sw, sh) = self.surface_size;
        let (cw, _) = self.size;
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let (Some(nw), Some(nh)) = (NonZeroU32::new(sw), NonZeroU32::new(sh)) else {
            return;
        };
        if surface.resize(nw, nh).is_err() {
            return;
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };
        let age = buffer.age();
        // The painter writes the content opaque (alpha 255) but for the frosted chrome's mark, which the keying
        // below needs, so the bytes are copied as they are (mdview's present does the same).
        shadow::copy_content(
            &self.bmp.pixels,
            cw as usize,
            &mut buffer,
            sw as usize,
            m as usize,
            false,
        );
        if let Some(key) = self.frost.key() {
            for &(x, y, w, h) in &self.frost.areas {
                let at = (x + m as usize, y + m as usize, w, h);
                frost::key_out(key, &mut buffer, sw as usize, at);
            }
        }
        if let Some(s) = self.shadow.as_mut() {
            s.paint_frame(&mut buffer, sw, sh, age);
            s.paint_corners(&mut buffer, sw, sh, &self.bmp.pixels, None);
        }
        let _ = buffer.present();
    }

    fn quit(&mut self, event_loop: &ActiveEventLoop) {
        if self.updates.blocks_quit() && self.restart.is_none() {
            return;
        }
        // Wayland: winit can't hide the window, and takes one let go off the screen only when the loop comes round,
        // which what the ending waits for would hold up. So the window goes now, and the ending runs on the next turn.
        #[cfg(target_os = "linux")]
        {
            self.begin_quit();
            if self.window.as_ref().is_some_and(|w| tray::on_wayland(w)) {
                self.let_window_go();
                let next = self.jobs.as_ref();
                if next.is_some_and(|p| p.send_event(UserEvent::Quit).is_ok()) {
                    return;
                }
            }
        }
        self.tear_down();
        event_loop.exit();
    }

    #[cfg(target_os = "linux")]
    fn begin_quit(&mut self) {
        if !std::mem::replace(&mut self.quitting, true) {
            // Wayland goes round the event loop once more before tear_down.
            self.notification_delivery.clear();
        }
    }

    /// What ending the app does, once, whichever way it ends: Quit (the menu, the icon, closing), or the loop ending
    /// without it ([`ApplicationHandler::exiting`]: on macOS Cmd+Q, the Dock's Quit, logging out). Keeps the window's
    /// size and place, puts a running effect's colour back and lets the meter go.
    ///
    /// A start made meanwhile must not be lost. From here on one is refused, so it waits for this copy to go
    /// (`claim_single_instance`) and opens its own window. One accepted just before, whose window this copy never came
    /// to show, has ended already: the app is started again in its place.
    fn tear_down(&mut self) {
        if std::mem::replace(&mut self.torn_down, true) {
            return;
        }
        self.downloaded_update = None;
        self.drain_deadline = None;
        if let Some(swap) = self.update_swap.take() {
            let _ = swap.join();
        }
        let mut notifications = std::mem::take(&mut self.notification_delivery);
        let waiting = notifications.shutdown_while(|| {
            let waiting = self.refuse_starts();
            // A speaker test still playing stops with the window.
            self.sound_stop.store(true, SeqCst);
            self.remember_geometry();
            self.prefs.save();
            // Gone from the screen at once: a second start on Windows looks for a window to bring forward.
            if let Some(w) = &self.window {
                w.set_visible(false);
            }
            #[cfg(windows)]
            {
                // Drop the HWND adapter while its window still exists.
                self.access = access::WindowAccess::default();
            }
            // The worker unmutes playback muted for a switch and puts a running effect's colour back before it leaves, and
            // the meter's thread is waited for: one
            // poll interval at most, and the endpoint is let go before the window is.
            self.device_idle = self.worker.stop();
            self.levels.stop();
            // A click on the start at sign-in row just before is still to be made. After the worker, whose unmute comes first.
            #[cfg(any(target_os = "macos", test))]
            if let Some(asks) = self.autostart_asks.take()
                && !asks.finish(crate::autostart::QUIT_WAIT)
            {
                crate::log::append("quitting while the system is still asked about Open at login");
            }
            waiting
        });
        // Counted only now: one accepted in the moment of the refusal has been counted by its thread since.
        self.start_again = if let Some((_, hidden)) = self.restart.as_mut() {
            *hidden &= waiting != Some(false) && self.asked.load(SeqCst) <= self.answered;
            None
        } else if self.asked.load(SeqCst) > self.answered {
            Some(false)
        } else {
            waiting
        };
        if let Some(hidden) = self.start_again {
            crate::log::append("started again while quitting; opening a new copy");
            start_again(hidden);
        }
    }

    /// The loop has ended, however it came to it.
    fn loop_ended(&mut self) {
        self.tear_down();
    }

    /// Refuses every later start, and takes the ones already accepted: `Some` when there were any, true when all of
    /// them were starts in the background.
    fn refuse_starts(&mut self) -> Option<bool> {
        #[cfg(windows)]
        {
            if let Some(t) = &self.tray {
                t.refuse_handovers();
            }
            if let Some(g) = &self.instance {
                g.publish_window(0);
            }
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(h) = self.handovers.take() {
            let waiting: Vec<_> = h.try_iter().collect();
            self.answered += waiting.len();
            return (!waiting.is_empty()).then(|| waiting.iter().all(|args| in_background(args)));
        }
        None
    }

    /// macOS and Linux: does what the second starts handed over ask for: the window, unless they were all in the
    /// background. Every one is taken, or the queue would fill and refuse the next.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn second_starts(&mut self) {
        #[cfg(target_os = "linux")]
        if self.quitting {
            return;
        }
        let asked: Vec<_> = self.handovers.iter().flat_map(|h| h.try_iter()).collect();
        self.answered += asked.len();
        if let Some(_args) = asked.iter().rfind(|args| !in_background(args)) {
            #[cfg(target_os = "linux")]
            {
                self.activation = activation_token(_args);
            }
            self.show_window();
        }
    }

    /// What the page shows has changed under whatever lies over it: a frosted list blurs it anew.
    fn page_changed(&mut self) {
        if let Some(m) = &mut self.fx.menu {
            m.under_changed();
        }
        self.redraw();
    }

    /// Keeps the window's size, place and maximized state in the prefs, for the next window: at the end, and on
    /// Wayland before the window is let go to hide it in the tray (it is made again from the prefs). A minimised
    /// window reports a size of 0 or the icon's: only a normal window's size is kept, and only if it is one the window
    /// can have. A maximized window keeps the size and place it had before, and opens maximized again; one the window
    /// manager tiled (Linux, where the shadow's route can tell) leaves the saved ones alone too.
    pub(super) fn remember_geometry(&mut self) {
        if let Some(w) = &self.window
            && w.is_minimized() != Some(true)
        {
            self.prefs.maximized = w.is_maximized();
        }
        if let Some(w) = &self.window
            && !w.is_maximized()
            && w.is_minimized() != Some(true)
            && !self.tiled()
        {
            // The size the next start asks for: on Wayland's shadow route the content's (the surface is larger by
            // the margin, and the next start grows its request by it again), on X11's the window's (the window
            // manager takes the request as the whole window there, not grown); elsewhere they are one.
            #[cfg(target_os = "linux")]
            let kept = if self.shadow.as_ref().map(|s| s.kind()) == Some("client-x11") {
                w.inner_size()
            } else {
                PhysicalSize::new(self.size.0, self.size.1)
            };
            #[cfg(not(target_os = "linux"))]
            let kept = w.inner_size();
            let s = kept.to_logical::<f64>(w.scale_factor());
            if let Some(size) = kept_size(s.width, s.height) {
                self.prefs.size = Some(size);
            }
            if let Ok(p) = w.outer_position() {
                self.prefs.pos = Some((p.x, p.y));
            }
        }
    }
}

/// What a finished read says about the lighting effect: a G6 that went away takes the effect with it (the worker
/// stops streaming frames it can't send), and the worker may also have stopped the effect itself, with the words for
/// a toast. `None` leaves the effect as it is.
/// `may_end` is [`ReadResult::may_end_effect`]: a G6 shown away by a read-back that is not the turn's last, or after
/// writes it all took, leaves the effect running.
fn effect_after_read(model: &mut Model, ended: Option<String>, may_end: bool) -> Option<Toast> {
    if may_end && matches!(model.conn, Conn::Away(_)) {
        model.effect = None;
        return None;
    }
    let msg = ended?;
    model.effect = None;
    Some(Toast::plain(msg))
}

/// Takes the single-instance mutex (`mdshared_app::single_mutex`, id [`g6_osaudio::desktop::INSTANCE_ID`]). `None`
/// when another copy runs in this session: it has been handed over to (its tray window shows its window) or
/// brought forward, and this start should end. One that is quitting does neither ([`App::refuse_starts`]): it is
/// waited for, and this start then is the first.
#[cfg(windows)]
fn claim_single_instance(restarted: bool) -> Option<mdshared_app::single_mutex::Guard> {
    claim_with(g6_osaudio::desktop::INSTANCE_ID, CLAIM_WAIT, restarted)
}

/// [`claim_single_instance`] for the application `id` (the tests have their own), waiting at most `wait`.
#[cfg(windows)]
fn claim_with(
    id: &str,
    wait: Duration,
    restarted: bool,
) -> Option<mdshared_app::single_mutex::Guard> {
    use mdshared_app::single_mutex::{self as single, Instance};
    /// How long a look for the running copy's window takes before the mutex is asked for again.
    const LOOK: Duration = Duration::from_millis(250);
    /// How long a copy that was brought forward is watched: one that was about to quit takes its window back.
    const WATCH: Duration = Duration::from_millis(500);
    let deadline = Instant::now() + wait;
    let left = || deadline.saturating_duration_since(Instant::now());
    loop {
        let running = match single::acquire(id) {
            Instance::First(guard) => return Some(guard),
            Instance::Running(r) => r,
        };
        // The mutex was asked for after the last look, so a copy that just ended isn't missed.
        if left().is_zero() {
            crate::log::report(
                "already running, but the running copy does not answer; this start ends",
            );
            return None;
        }
        if restarted {
            std::thread::sleep(left().min(Duration::from_millis(20)));
            continue;
        }
        // None while a copy starts, and while one quits.
        let Some(window) = running.wait_window(left().min(LOOK)) else {
            std::thread::sleep(left().min(Duration::from_millis(20)));
            continue;
        };
        if single::send(id, window, &[]) {
            return None;
        }
        // Not taken: the copy has no tray icon, so its published window is the winit one; or it is hung; or it began
        // to quit. Its visible main window is brought forward instead, and is still there a moment later unless it
        // quits.
        let main = running.pid().and_then(single::main_window_of);
        single::bring_forward(main.unwrap_or(window));
        let watched = Instant::now() + WATCH;
        while running.window().is_some() {
            if Instant::now() >= watched {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// How long a second start keeps asking a first copy that doesn't answer: it may be on its way out, and lets its lock
/// go when its last write to the G6 is done. Longer than quitting can take: the device worker's longest wait (playback
/// is still to be unmuted), the icon's thread on Windows, the changes to Open at login on macOS, and some room for the
/// meter's last poll and the rest.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
const CLAIM_WAIT: Duration = crate::worker::STOP_MUTED
    .saturating_add(g6_osaudio::desktop::TRAY_STOP)
    .saturating_add(if cfg!(target_os = "macos") {
        crate::autostart::QUIT_WAIT
    } else {
        Duration::ZERO
    })
    .saturating_add(Duration::from_secs(2));

/// What makes this the one running copy on macOS and Linux, held until nothing of it writes to the G6 any more.
#[cfg(any(target_os = "macos", target_os = "linux"))]
struct OneCopy {
    /// The lock file of versions up to 0.7.0 (`instance.lock` in the data folder). They look at nothing else, so
    /// without it an old copy (an AppImage left in the autostart folder, say) and this one would run side by side.
    /// Before `guard`, so it is let go first: who gets the guard finds it free. It can go a few releases from now.
    _old: Option<std::fs::File>,
    /// The toolkit's lock and socket; `None` where no lock can be had.
    guard: Option<mdshared_app::single_local::Guard>,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl OneCopy {
    /// Lets the next copy start, when the device worker is done (`idle`). If it isn't, the locks stay until the
    /// process is gone and its threads with it: two copies never write to the G6 at once.
    fn let_go(self, idle: bool) {
        if idle {
            drop(self);
        } else {
            std::mem::forget(self);
        }
    }
}

/// macOS and Linux: one running copy per user, through the toolkit's `single_local` (id
/// [`g6_osaudio::desktop::INSTANCE_ID`]): a lock file in a private folder of the user's elects the first copy, and a
/// second start asks it over a Unix socket beside the lock to show its window ([`UserEvent::HandOver`]), then ends.
/// The lock goes with the process, crash or not. A `--tray` start (start at sign-in) says so ([`BACKGROUND`]), and the
/// first copy's window stays as it is. `Err` when this start should end. Where no lock can be had (no private folder,
/// a file system without `flock`) the start runs without one, and says so in the log.
///
/// A copy that is quitting refuses ([`App::refuse_starts`]), in the background or not, and is waited for: this start
/// then is the first.
///
/// On macOS a second click on the app starts no second copy: LaunchServices sends the running one a reopen
/// ([`UserEvent::Reopen`]). This is for a start by its path, from a terminal or at login.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn claim_single_instance(tray: bool, restarted: bool) -> Result<OneCopy, ()> {
    use mdshared_app::single_local::acquire;
    let old = || match g6_device::data_dir().map(|d| old_lock(&d)) {
        Some(Ok(lock)) => Ok(Some(lock)),
        Some(Err(Some(why))) => {
            crate::log::report(&format!("the lock of older versions is unavailable: {why}"));
            Ok(None)
        }
        Some(Err(None)) => Err(()),
        None => Ok(None),
    };
    claim_with(
        || acquire(g6_osaudio::desktop::INSTANCE_ID),
        old,
        tray,
        &activation_args(),
        restarted,
        CLAIM_WAIT,
    )
}

/// [`claim_single_instance`], with how the two locks are asked for (the tests have a folder of their own), what is
/// handed over and how long a first copy that doesn't answer is asked.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn claim_with(
    acquire: impl Fn() -> std::io::Result<mdshared_app::single_local::Instance>,
    old_lock: impl Fn() -> Result<Option<std::fs::File>, ()>,
    tray: bool,
    args: &[std::ffi::OsString],
    restarted: bool,
    wait: Duration,
) -> Result<OneCopy, ()> {
    use mdshared_app::single_local::Instance;
    let background = [BACKGROUND.into()];
    let args: &[std::ffi::OsString] = if tray { &background } else { args };
    const PAUSE: Duration = Duration::from_millis(100);
    const ASK: Duration = Duration::from_secs(1);
    let deadline = Instant::now() + wait;
    let left = || deadline.saturating_duration_since(Instant::now());
    let guard = loop {
        let running = match acquire() {
            Ok(Instance::First(guard)) => break Some(guard),
            Ok(Instance::Running(r)) => r,
            Err(e) => {
                crate::log::report(&format!("instance lock unavailable: {e}"));
                break None;
            }
        };
        // The lock was asked for after the last try to hand over, so a copy that just ended isn't missed.
        if left().is_zero() {
            crate::log::report(
                "already running, but the running copy does not answer; this start ends",
            );
            return Err(());
        }
        if !restarted && running.send(args, left().min(ASK)) {
            if tray {
                crate::log::append("already running; this start in the background ends");
            } else {
                eprintln!("g6-gui: already running; its window is shown");
            }
            return Err(());
        }
        std::thread::sleep(left().min(PAUSE));
    };
    // An old copy may be on its way out too; it can't be asked for anything.
    let deadline = if restarted {
        deadline
    } else {
        Instant::now() + wait.min(ASK)
    };
    let old = loop {
        match old_lock() {
            Ok(lock) => break lock,
            Err(()) if Instant::now() < deadline => std::thread::sleep(PAUSE),
            Err(()) => {
                crate::log::report(
                    "an older copy of mdmix is running; quit it to use this one. This start ends",
                );
                #[cfg(all(target_os = "macos", not(test)))]
                if !tray && !std::env::args().any(|a| a == crate::args::NO_REOPEN) {
                    reopen_bundle();
                }
                return Err(());
            }
        }
    };
    Ok(OneCopy { _old: old, guard })
}

/// The lock file of versions up to 0.7.0 in `dir`, locked. `Err(None)` when an old copy holds it, `Err(Some(why))`
/// when it could not be made or locked for another reason.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn old_lock(dir: &std::path::Path) -> Result<std::fs::File, Option<String>> {
    let path = dir.join("instance.lock");
    let why = |e: std::io::Error| Some(format!("{}: {e}", path.display()));
    std::fs::create_dir_all(dir).map_err(why)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(why)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(None),
        Err(std::fs::TryLockError::Error(e)) => Err(why(e)),
    }
}

/// macOS: opens the bundle this copy runs from, as 0.7.0 did: LaunchServices hands a running copy of it the reopen,
/// which shows its window. Should it start a new copy instead (the old one has just gone, or runs from another
/// place), that one opens its window as usual, and [`crate::args::NO_REOPEN`] keeps it from opening yet another.
#[cfg(all(target_os = "macos", not(test)))]
fn reopen_bundle() {
    if let Some(mut open) = open_bundle() {
        // Spawned, not waited for: this start ends at once, and `open` is not held up by it.
        let _ = open.args(["--args", crate::args::NO_REOPEN]).spawn();
    }
}

/// macOS: `open` with the bundle this copy runs from; `None` outside one.
#[cfg(all(target_os = "macos", not(test)))]
fn open_bundle() -> Option<std::process::Command> {
    let exe = std::env::current_exe().ok()?;
    let bundle = exe
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))?;
    let mut open = std::process::Command::new("/usr/bin/open");
    open.arg(bundle);
    Some(open)
}

/// Starts the app again as this copy ends, with its window or hidden as `--tray` has it. The new copy waits for this
/// one's lock. The tests start nothing.
fn start_again(hidden: bool) {
    #[cfg(not(test))]
    {
        use std::process::{Command, Stdio};
        // A new instance of the bundle, as Finder starts one; elsewhere the program (an AppImage itself).
        #[cfg(target_os = "macos")]
        let bundle = open_bundle().map(|mut open| {
            open.args(["-n", "--args"]);
            open
        });
        #[cfg(not(target_os = "macos"))]
        let bundle: Option<Command> = None;
        let command = bundle.map_or_else(|| crate::program_path().map(Command::new), Ok);
        let started = command.and_then(|mut c| {
            if hidden {
                c.arg("--tray");
            }
            #[cfg(unix)]
            {
                // Not taken along when this one's group is ended; and nothing of what an AppImage's runtime, or the
                // launcher that started this copy, set for this copy alone.
                use std::os::unix::process::CommandExt;
                c.process_group(0);
                for var in ["APPDIR", "ARGV0", "OWD", "XDG_ACTIVATION_TOKEN"] {
                    c.env_remove(var);
                }
            }
            c.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        });
        if let Err(e) = started {
            crate::log::report(&format!("could not be started again: {e}"));
        }
    }
    #[cfg(test)]
    let _ = hidden;
}

/// What a start in the background (`--tray`) hands over: nothing is to be shown for it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const BACKGROUND: &str = "--background";

/// Whether what a second start handed over says it was one in the background.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn in_background(args: &[std::ffi::OsString]) -> bool {
    args.iter().any(|a| a == BACKGROUND)
}

/// The argument a second start hands its Wayland activation token over in: with it the compositor lets the first
/// copy's window come to the front.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const ACTIVATION: &str = "--activation-token=";

/// What a second start hands over: the token the launcher gave it, if any.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn activation_args() -> Vec<std::ffi::OsString> {
    std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .filter(|t| cfg!(target_os = "linux") && !t.is_empty())
        .map(|t| format!("{ACTIVATION}{t}").into())
        .into_iter()
        .collect()
}

/// The token in what a second start handed over. It goes to the compositor and nowhere else.
#[cfg(target_os = "linux")]
fn activation_token(args: &[std::ffi::OsString]) -> Option<String> {
    args.iter()
        .filter_map(|a| a.to_str()?.strip_prefix(ACTIVATION))
        .find(|t| !t.is_empty() && t.len() <= 512 && !t.contains(char::is_control))
        .map(String::from)
}

/// A window size (logical px) worth keeping for the next window: rounded, and only one the window can have.
fn kept_size(w: f64, h: f64) -> Option<(u32, u32)> {
    let size = (w.round() as u32, h.round() as u32);
    (size.0 >= prefs::MIN.0 && size.1 >= prefs::MIN.1).then_some(size)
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
        if std::mem::take(&mut self.tray_at_start) {
            self.start_tray();
        }
        // Wayland has no hidden window: its first frame would put it on screen. A start in the tray makes it when the
        // icon (or a second start) asks for it.
        #[cfg(target_os = "linux")]
        if self.start_hidden
            && winit::platform::wayland::ActiveEventLoopExtWayland::is_wayland(event_loop)
        {
            self.let_go = true;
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
        #[cfg(target_os = "linux")]
        let attributes = window::identify(attributes, APP_ID, Some(APP_PNG));
        #[cfg(not(target_os = "linux"))]
        let attributes = window::identify(attributes, APP_ID, None);
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::WindowAttributesExtWindows;
            attributes.with_undecorated_shadow(true)
        };
        #[cfg(target_os = "linux")]
        let attributes = shadow::prepare(attributes, self.prefs.corners, event_loop);
        #[cfg(target_os = "linux")]
        {
            self.transparent = attributes.transparent;
        }
        #[cfg(target_os = "linux")]
        let attributes = match self.activation.take() {
            Some(token) => {
                use winit::platform::startup_notify::WindowAttributesExtStartupNotify;
                attributes.with_activation_token(winit::window::ActivationToken::from_raw(token))
            }
            None => attributes,
        };
        // Wayland tells a window of the focus when it gets it, and of nothing when it doesn't. One believed to have it
        // would never be brought forward (`App::show_window`).
        if cfg!(target_os = "linux") {
            self.focused = false;
        }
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
        #[cfg(target_os = "linux")]
        {
            // No backdrop on Linux (`Os::backdrop`): KWin's blur is neither offered nor asked for.
            self.shadow = shadow::attach(&window, self.prefs.corners, prefs::MIN);
        }
        self.scale = window.scale_factor() as f32;
        self.maximized = window.is_maximized();
        let s: PhysicalSize<u32> = window.inner_size();
        self.set_surface_size(s);
        let surface = softbuffer::Context::new(window.clone())
            .and_then(|c| softbuffer::Surface::new(&c, window.clone()));
        match surface {
            #[allow(unused_mut)]
            Ok(s) => {
                self.surface = Some(s);
                self.sync_alpha();
            }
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
        // The adapter subclasses the HWND while it is still hidden.
        #[cfg(windows)]
        if let (Some(window), Some(proxy)) = (&self.window, &self.jobs) {
            self.access = access::WindowAccess::default();
            self.access.adapter = Some(accesskit_winit::Adapter::with_event_loop_proxy(
                event_loop,
                window,
                proxy.clone(),
            ));
        }
        self.draw();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if self.torn_down {
            return;
        }
        match event {
            UserEvent::Update(event) => {
                if self.update_event(*event) {
                    self.quit(event_loop);
                }
            }
            #[cfg(windows)]
            UserEvent::Access(event) => self.access_event(event_loop, event),
            UserEvent::Read(r) => self.read_done(*r),
            UserEvent::NoticeClicked(session) => self.notification_clicked(session),
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            UserEvent::Tray(e) => self.tray_event(event_loop, e),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            UserEvent::MenuBar => self.menu_bar_events(event_loop),
            #[cfg(target_os = "linux")]
            UserEvent::Quit => self.quit(event_loop),
            // Asked for before Quit was: the app ends without the window.
            #[cfg(target_os = "linux")]
            UserEvent::Reshow if self.quitting => {}
            #[cfg(target_os = "linux")]
            UserEvent::Reshow => {
                self.let_go = false;
                self.start_hidden = false;
                self.resumed(event_loop);
                self.window_shown();
            }
            #[cfg(target_os = "macos")]
            UserEvent::Reopen => {
                self.answered += 1;
                self.show_window();
            }
            #[cfg(target_os = "macos")]
            UserEvent::Autostart(click, answer) => self.autostart_answer(click, answer),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            UserEvent::HandOver => self.second_starts(),
            UserEvent::TrayGrace => {
                // Linux: also a window hidden since, whose icon went with the desktop's shell and didn't come back.
                let hidden = self.start_hidden || (cfg!(target_os = "linux") && self.hidden);
                if self.grace_over(Instant::now(), hidden, self.icon_shown()) {
                    crate::log::report(
                        "the notification-area icon is not shown yet; showing the window",
                    );
                    self.show_window();
                }
            }
            UserEvent::ProfileChosen(path) => self.profile_chosen(path),
            UserEvent::Job(text) => {
                self.sounding = false;
                self.speaker_testing = false;
                self.say(Toast::plain(text));
                self.page_changed();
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
                if self.meters.apply(e, Instant::now())
                    && seen
                    && let Some(window) = &self.window
                {
                    window.request_redraw();
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        #[cfg(windows)]
        if let (Some(adapter), Some(window)) = (&mut self.access.adapter, &self.window) {
            adapter.process_event(window, &event);
        }
        match event {
            WindowEvent::CloseRequested => self.close_or_hide(event_loop),
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(s) => {
                if let Some(w) = &self.window {
                    self.maximized = w.is_maximized();
                }
                // A maximize, restore or tile changes the margin: the shadow first, then the content's size.
                #[cfg(target_os = "linux")]
                self.sync_shadow();
                self.set_surface_size(s);
                self.check_minimized();
                #[cfg(target_os = "macos")]
                self.refocus();
                // A minimised window polls no level; a restored one starts again.
                self.sync_meter();
                self.redraw();
            }
            WindowEvent::Occluded(o) => {
                self.occluded = o;
                if !o {
                    self.redraw();
                }
                // macOS tells of a minimise (into the Dock) only by the window being covered.
                #[cfg(target_os = "macos")]
                {
                    self.check_minimized();
                    self.refocus();
                }
                self.sync_meter();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale = scale_factor as f32;
                #[cfg(target_os = "linux")]
                self.sync_shadow();
                if let Some(s) = self.window.as_ref().map(|w| w.inner_size()) {
                    self.set_surface_size(s);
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
                #[cfg(target_os = "linux")]
                self.sync_shadow();
                #[cfg(target_os = "macos")]
                if f {
                    self.want_focus = false;
                }
                if !f {
                    self.focus_lost();
                }
                if f {
                    self.sync_motion();
                }
                self.sync_frost();
                self.redraw();
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = Mods::from_winit(m.state());
                self.logo = !keys::MAC && m.state().super_key();
            }
            WindowEvent::CursorMoved { position, .. } => {
                // Surface px to content px: on the shadow's resize band negative or past the content (an edge).
                #[cfg(target_os = "linux")]
                let (x, y) = shadow::to_content(self.margin(), position.x, position.y);
                #[cfg(not(target_os = "linux"))]
                let (x, y) = (position.x, position.y);
                self.pointer_moved(x as f32 / self.scale, y as f32 / self.scale);
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer = None;
                self.fx.bar.leave();
                // What the pointer looks like outside is not ours to know: tell the window again when it is back.
                self.cursor.forget();
                self.redraw();
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let Some((x, y)) = self.pointer else {
                    if state == ElementState::Released {
                        self.release_without_position();
                    }
                    return;
                };
                match state {
                    ElementState::Pressed => self.pressed_at(x, y),
                    ElementState::Released => {
                        if self.released_at(x, y) {
                            // the title bar's close button: hides to the tray like any other close
                            self.close_or_hide(event_loop);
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
                        self.wheel_beside_menu(dy);
                    }
                } else if self.capture.is_none() && self.fx.bar.held().is_none() {
                    self.scroll_by(dy);
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => self.key(event_loop, &event, is_synthetic),
            _ => {}
        }
    }

    /// The loop ends without Quit (macOS: Cmd+Q, the Dock's Quit, logging out): the same ending runs, once. After
    /// Quit it has run already. Also when a window or its surface could not be made: that can be one made again long
    /// after the start (`UserEvent::Reshow`), with an effect running whose colour is to be put back.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.loop_ended();
    }

    /// The wait for a frame ended: draw it.
    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        self.timer_redraw(cause);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if self.updates_stopping() {
            return;
        }
        let update_wake = self.update_tick(now);
        let paused = self.device_paused();
        if self.has_pending_notices() && !self.allows_notices() {
            self.silence_notices();
        }
        self.say_kept();
        if !paused {
            // A dragged slider's value that waited out the throttle goes now.
            if let Some(cmd) = self.desk.tick(&self.model, now) {
                self.send_ticked(cmd);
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
            let meant = self.desk.output_meant(&self.model);
            if let Some(t) = self.desk.timed_out(&mut self.model, now) {
                self.sync_dialog();
                self.say(t);
                self.page_changed();
            }
            self.follow_output(meant);
        }
        self.bar_tick(now);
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
            update_wake,
            #[cfg(windows)]
            self.access_wake(now),
            self.visual_deadline(self.window.is_some()),
            self.fx.bar.deadline(),
            (!paused).then(|| self.desk.due()).flatten(),
            (!paused).then(|| self.desk.settle_due()).flatten(),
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

impl App {
    fn visual_deadline(&self, has_window: bool) -> Option<Instant> {
        let can_draw =
            has_window && !self.hidden && !self.start_hidden && self.size.0 > 0 && self.size.1 > 0;
        frame_deadline(can_draw, self.deadline, self.fx.tip.deadline())
            .into_iter()
            .chain(self.fx.toasts.deadline())
            .min()
    }
}

fn frame_deadline(
    can_draw: bool,
    animation: Option<Instant>,
    tooltip: Option<Instant>,
) -> Option<Instant> {
    can_draw
        .then(|| animation.into_iter().chain(tooltip).min())
        .flatten()
}

#[cfg(test)]
mod tests;
