//! Deliver notices on their own thread. Linux replies asynchronously, and dropping the notifier
//! may wait up to five seconds. The window only receives click events.

use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

use mdshared_ui::notify::{Availability, Event, Id, Identity, Notification, Notifier};
use winit::event_loop::EventLoopProxy;

use super::{APP_ID, App, UserEvent};
use crate::notices::{Notice, Observation};

// Keep this ID in step with the uninstaller. Both the installed and portable app use it.
const TOAST_ID: &str = "Kaan88.mdmix";
const NOTICE_TAG: &str = "status";
const STOP_WAIT: Duration = Duration::from_millis(500);

enum Command {
    Show {
        notice: Notice,
        enabled: Weak<()>,
        background: Weak<()>,
    },
    Events,
    Clear,
}

#[derive(Default)]
pub(super) struct Delivery {
    sender: Option<Arc<mpsc::Sender<Command>>>,
    done: Option<mpsc::Receiver<()>>,
    enabled: Option<Arc<()>>,
    background: Option<Arc<()>>,
}

impl Delivery {
    pub(super) fn shutdown_while<T>(&mut self, stop: impl FnOnce() -> T) -> T {
        let deadline = Instant::now() + STOP_WAIT;
        self.begin_shutdown();
        let result = stop();
        self.wait_until(deadline);
        result
    }
    fn show(&mut self, notice: Notice, proxy: &EventLoopProxy<UserEvent>) {
        if self.sender.is_none() {
            let (tx, rx) = mpsc::channel();
            let tx = Arc::new(tx);
            let wake = Arc::downgrade(&tx);
            let proxy = proxy.clone();
            let (done_tx, done) = mpsc::channel();
            match std::thread::Builder::new()
                .name("mdmix-notifications".into())
                .spawn(move || {
                    deliver(
                        rx,
                        || open_notifier(wake.clone()),
                        |session| {
                            let _ = proxy.send_event(UserEvent::NoticeClicked(session));
                        },
                    );
                    let _ = done_tx.send(());
                }) {
                Ok(_) => {
                    self.sender = Some(tx);
                    self.done = Some(done);
                }
                Err(e) => {
                    crate::log::append(&format!("Desktop notifications could not start: {e}"));
                    return;
                }
            }
        }
        self.queue(notice);
    }

    fn queue(&mut self, notice: Notice) {
        let enabled = self.enabled.get_or_insert_with(Arc::default);
        let background = self.background.get_or_insert_with(Arc::default);
        if let Some(tx) = &self.sender
            && let Err(e) = tx.send(Command::Show {
                notice,
                enabled: Arc::downgrade(enabled),
                background: Arc::downgrade(background),
            })
        {
            self.sender = None;
            crate::log::append(&format!("Desktop notification could not be queued: {e}"));
        }
    }

    pub(super) fn foreground(&mut self) {
        self.background = None;
    }

    pub(super) fn clear(&mut self) {
        self.foreground();
        self.enabled = None;
        if let Some(tx) = &self.sender {
            let _ = tx.send(Command::Clear);
        }
    }

    pub(super) fn begin_shutdown(&mut self) {
        self.clear();
        self.sender = None;
    }

    pub(super) fn wait_until(&mut self, deadline: Instant) {
        if let Some(done) = self.done.take() {
            let _ = done.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
    }
}

#[cfg(windows)]
fn icon_at(path: &std::path::Path) -> std::io::Result<()> {
    let png = include_bytes!("../../assets/linux/g6-gui.png");
    if std::fs::read(path).is_ok_and(|old| old == png) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    g6_device::replace_file_bytes(path, png)
}

fn notification_icon() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        let path = crate::prefs::Prefs::path()?.with_file_name("notification-icon.png");
        match icon_at(&path) {
            Ok(()) => Some(path),
            Err(e) => {
                crate::log::append(&format!(
                    "Desktop notification icon could not be saved: {e}"
                ));
                None
            }
        }
    }
    #[cfg(not(windows))]
    None
}

fn open_notifier(wake: Weak<mpsc::Sender<Command>>) -> std::io::Result<Notifier> {
    let icon = notification_icon();
    let identity = Identity {
        name: crate::APP_NAME,
        app_id: if cfg!(windows) { TOAST_ID } else { APP_ID },
        icon: icon.as_deref(),
    };
    let wake = move || {
        if let Some(tx) = wake.upgrade() {
            let _ = tx.send(Command::Events);
        }
    };
    #[cfg(target_os = "linux")]
    return Notifier::new_background(&identity, wake);
    #[cfg(not(target_os = "linux"))]
    Notifier::new(&identity, wake)
}

trait Backend {
    fn show(&mut self, notice: &Notification) -> std::io::Result<Id>;
    fn events(&mut self) -> Vec<Event>;
    fn close(&mut self, id: Id) -> std::io::Result<()>;
    fn unavailable(&self) -> bool;
}

impl Backend for Notifier {
    fn show(&mut self, notice: &Notification) -> std::io::Result<Id> {
        Notifier::show(self, notice)
    }
    fn events(&mut self) -> Vec<Event> {
        Notifier::events(self)
    }
    fn close(&mut self, id: Id) -> std::io::Result<()> {
        Notifier::close(self, id)
    }
    fn unavailable(&self) -> bool {
        self.availability() == Availability::Unavailable
    }
}

fn deliver<B: Backend>(
    rx: mpsc::Receiver<Command>,
    mut open: impl FnMut() -> std::io::Result<B>,
    mut clicked: impl FnMut(Weak<()>),
) {
    let mut notifier = None;
    let mut shown = None;
    let mut enabled = Weak::new();
    let mut unavailable = false;
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Command::Show {
                notice,
                enabled: session,
                background,
            } if background.strong_count() != 0 && session.strong_count() != 0 => {
                enabled = session;
                if notifier.is_none() {
                    match open() {
                        Ok(n) => notifier = Some(n),
                        Err(e) => {
                            crate::log::append(&format!("Desktop notifications unavailable: {e}"))
                        }
                    }
                }
                let Some(n) = notifier
                    .as_mut()
                    .filter(|_| background.strong_count() != 0 && enabled.strong_count() != 0)
                else {
                    continue;
                };
                match n.show(&message(notice)) {
                    Ok(id) => shown = Some(id),
                    Err(e) => {
                        crate::log::append(&format!("Desktop notification could not be shown: {e}"))
                    }
                }
            }
            Command::Show { .. } => {}
            Command::Events => {
                if let Some(n) = &mut notifier {
                    let before = unavailable;
                    unavailable = n.unavailable();
                    if unavailable && !before {
                        crate::log::append("Desktop notifications unavailable");
                    }
                    for event in n.events() {
                        if matches!(event, Event::Clicked(id) if Some(id) == shown)
                            && enabled.strong_count() != 0
                        {
                            clicked(enabled.clone());
                        }
                    }
                }
            }
            Command::Clear => {
                enabled = Weak::new();
                close(notifier.as_mut(), &mut shown);
            }
        }
    }
    close(notifier.as_mut(), &mut shown);
}

fn message(notice: Notice) -> Notification {
    let body = match notice {
        Notice::Output(output) => format!("The output changed to {}.", output.name()),
        Notice::Connection(true) => "The G6 connected again.".into(),
        Notice::Connection(false) => "The G6 was disconnected.".into(),
        Notice::EffectStopped => "The lighting effect stopped because of an error.".into(),
    };
    Notification::new(crate::APP_NAME, body).tagged(NOTICE_TAG)
}

fn close(notifier: Option<&mut impl Backend>, shown: &mut Option<Id>) {
    if let (Some(n), Some(id)) = (notifier, shown.take())
        && let Err(e) = n.close(id)
    {
        crate::log::append(&format!("Desktop notification could not be closed: {e}"));
    }
}

impl App {
    pub(super) fn has_pending_notices(&self) -> bool {
        self.notices.pending() || self.notification_delivery.background.is_some()
    }
    pub(super) fn allows_notices(&self) -> bool {
        #[cfg(target_os = "linux")]
        if self.quitting {
            return false;
        }
        self.prefs.notifications
            && self.model.os.notifications
            && !self.torn_down
            && !self.failed
            && (self.hidden
                || self.start_hidden
                || self
                    .window
                    .as_ref()
                    .and_then(|w| w.is_minimized())
                    .unwrap_or(self.minimized))
    }

    pub(super) fn observe_notices(&mut self, now: Instant, observed: Observation) {
        let allowed = self.notices.needs_visibility(&observed) && self.allows_notices();
        for notice in self.notices.observe(now, allowed, observed) {
            #[cfg(test)]
            self.notices_sent.push(notice);
            if let Some(proxy) = &self.jobs {
                self.notification_delivery.show(notice, proxy);
            }
        }
    }

    pub(super) fn silence_notices(&mut self) {
        self.notices.silence();
        self.notification_delivery.foreground();
    }

    pub(super) fn notification_clicked(&mut self, session: Weak<()>) {
        if session.strong_count() != 0 {
            self.show_window();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn showing_the_window_invalidates_a_queued_notice() {
        let (mut app, _) = super::super::tests::test_app();
        let (tx, rx) = mpsc::channel();
        app.notification_delivery.sender = Some(Arc::new(tx));
        app.hidden = true;
        app.minimized = true;
        app.notification_delivery.queue(Notice::EffectStopped);
        assert!(app.has_pending_notices());
        app.show_window();
        assert!(!app.has_pending_notices());
        assert!(
            app.minimized,
            "window events still own the cached minimize state"
        );
        let Command::Show { background, .. } = rx.try_recv().unwrap() else {
            panic!("expected a queued notice")
        };
        assert_eq!(background.strong_count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_first_wayland_quit_step_closes_delivery_and_refuses_new_notices() {
        let (mut app, _) = super::super::tests::test_app();
        let (tx, rx) = mpsc::channel();
        app.notification_delivery.sender = Some(Arc::new(tx));
        app.model.os = crate::os::Os::LINUX;
        app.prefs.notifications = true;
        app.hidden = true;
        app.notification_delivery.queue(Notice::EffectStopped);
        assert!(app.allows_notices());
        app.begin_quit();
        assert!(!app.allows_notices());
        let Command::Show {
            enabled,
            background,
            ..
        } = rx.try_recv().unwrap()
        else {
            panic!("expected queued notice");
        };
        assert_eq!((enabled.strong_count(), background.strong_count()), (0, 0));
        assert!(matches!(rx.try_recv(), Ok(Command::Clear)));
    }

    #[test]
    fn all_notice_kinds_share_the_same_replacement_tag() {
        for notice in [
            Notice::Output(g6_proto::model::Output::Speakers),
            Notice::Connection(false),
            Notice::EffectStopped,
        ] {
            assert_eq!(message(notice).tag.as_deref(), Some(NOTICE_TAG));
        }
    }

    #[test]
    fn an_overdue_shutdown_does_not_wait_for_delivery() {
        let (tx, done) = mpsc::channel();
        let mut delivery = Delivery {
            done: Some(done),
            ..Default::default()
        };
        delivery.begin_shutdown();
        let start = Instant::now();
        delivery.wait_until(start);
        assert!(start.elapsed() < STOP_WAIT / 2);
        assert!(tx.send(()).is_err());
    }

    #[test]
    fn shutdown_waits_for_delivery_within_the_original_budget() {
        let (tx, done) = mpsc::channel();
        let mut delivery = Delivery {
            done: Some(done),
            ..Default::default()
        };
        let start = Instant::now();
        delivery.wait_until(start + Duration::from_millis(60));
        assert!(start.elapsed() >= Duration::from_millis(60));
        assert!(tx.send(()).is_err());

        let (tx, done) = mpsc::channel();
        delivery.done = Some(done);
        let mut worker_done = Instant::now();
        delivery.shutdown_while(|| {
            std::thread::sleep(STOP_WAIT);
            worker_done = Instant::now();
        });
        assert!(worker_done.elapsed() < STOP_WAIT / 2);
        assert!(tx.send(()).is_err());
    }

    #[test]
    fn delivery_checks_tokens_retries_and_closes_the_last_notice() {
        use std::cell::RefCell;
        use std::rc::Rc;
        struct Fake(Rc<RefCell<Vec<&'static str>>>);
        impl Backend for Fake {
            fn show(&mut self, _: &Notification) -> std::io::Result<Id> {
                self.0.borrow_mut().push("show");
                Ok(Id(7))
            }
            fn events(&mut self) -> Vec<Event> {
                vec![Event::Clicked(Id(7))]
            }
            fn close(&mut self, id: Id) -> std::io::Result<()> {
                assert_eq!(id, Id(7));
                self.0.borrow_mut().push("close");
                Ok(())
            }
            fn unavailable(&self) -> bool {
                false
            }
        }
        let trace = Rc::new(RefCell::new(Vec::new()));
        let (tx, rx) = mpsc::channel();
        let live = Arc::new(());
        let opened_in_background = Arc::new(());
        let mut opening_token = Some(opened_in_background);
        let alive = Arc::downgrade(&live);
        let show = |enabled, background| Command::Show {
            notice: Notice::EffectStopped,
            enabled,
            background,
        };
        tx.send(show(alive.clone(), Weak::new())).unwrap();
        tx.send(show(Weak::new(), alive.clone())).unwrap();
        tx.send(show(alive.clone(), alive.clone())).unwrap(); // open fails
        tx.send(show(
            alive.clone(),
            Arc::downgrade(opening_token.as_ref().unwrap()),
        ))
        .unwrap(); // foreground during open
        tx.send(show(alive.clone(), alive.clone())).unwrap();
        tx.send(Command::Events).unwrap();
        tx.send(Command::Events).unwrap(); // the click handler retired the enabled token
        tx.send(Command::Clear).unwrap();
        let next_session = Arc::new(());
        tx.send(show(
            Arc::downgrade(&next_session),
            Arc::downgrade(&next_session),
        ))
        .unwrap();
        drop(tx);
        let mut live = Some(live);
        let mut attempts = 0;
        deliver(
            rx,
            || {
                attempts += 1;
                trace.borrow_mut().push("open");
                if attempts == 1 {
                    return Err(std::io::Error::other("test refusal"));
                }
                opening_token.take();
                Ok(Fake(trace.clone()))
            },
            |_| {
                trace.borrow_mut().push("click");
                live.take();
            },
        );
        assert_eq!(
            *trace.borrow(),
            ["open", "open", "show", "click", "close", "show", "close"]
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_toast_icon_repairs_partial_or_outdated_content() {
        let path =
            std::env::temp_dir().join(format!("mdmix-notice-icon-{}.png", std::process::id()));
        icon_at(&path).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            include_bytes!("../../assets/linux/g6-gui.png")
        );
        std::fs::write(&path, b"existing icon").unwrap();
        icon_at(&path).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            include_bytes!("../../assets/linux/g6-gui.png")
        );
        std::fs::remove_file(path).unwrap();
    }
}
