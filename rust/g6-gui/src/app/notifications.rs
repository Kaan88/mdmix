//! Deliver notices through the toolkit. Its pinned Linux backend can wait on D-Bus, so delivery
//! and cleanup run on their own thread. The window only receives click events.
//! At toolkit 1641f1e3, Linux show/close return before the server answers. Log failures via
//! availability() on wakes then, and keep Drop off the UI thread (it can wait up to five seconds).

use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

use mdshared_ui::notify::{Event, Id, Identity, Notification, Notifier};
use winit::event_loop::EventLoopProxy;

use super::{APP_ID, App, UserEvent};
use crate::notices::{Notice, Observation};

// Keep this ID in step with the uninstaller. Both the installed and portable app use it.
const TOAST_ID: &str = "Kaan88.mdmix";
const NOTICE_TAG: &str = "status";
pub(super) const STOP_WAIT: Duration = Duration::from_millis(500);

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
                    deliver(rx, wake, proxy);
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
    use std::io::{ErrorKind, Write};

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::File::create_new(path) {
        Ok(mut file) => {
            let written = file.write_all(include_bytes!("../../assets/linux/g6-gui.png"));
            drop(file);
            if written.is_err() {
                let _ = std::fs::remove_file(path);
            }
            written
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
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

fn deliver(
    rx: mpsc::Receiver<Command>,
    wake: Weak<mpsc::Sender<Command>>,
    proxy: EventLoopProxy<UserEvent>,
) {
    let mut notifier: Option<Notifier> = None;
    let mut shown = None;
    let mut enabled = Weak::new();
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Command::Show {
                notice,
                enabled: session,
                background,
            } if background.strong_count() != 0 => {
                enabled = session;
                if notifier.is_none() {
                    let icon = notification_icon();
                    let identity = Identity {
                        name: crate::APP_NAME,
                        app_id: if cfg!(windows) { TOAST_ID } else { APP_ID },
                        icon: icon.as_deref(),
                    };
                    let wake = wake.clone();
                    match Notifier::new(&identity, move || {
                        if let Some(tx) = wake.upgrade() {
                            let _ = tx.send(Command::Events);
                        }
                    }) {
                        Ok(n) => notifier = Some(n),
                        Err(e) => {
                            crate::log::append(&format!("Desktop notifications unavailable: {e}"))
                        }
                    }
                }
                let Some(n) = notifier.as_mut().filter(|_| background.strong_count() != 0) else {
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
                if let Some(n) = &notifier {
                    for event in n.events() {
                        if matches!(event, Event::Clicked(_)) && enabled.strong_count() != 0 {
                            let _ = proxy.send_event(UserEvent::NoticeClicked(enabled.clone()));
                        }
                    }
                }
            }
            Command::Clear => close(&mut notifier, &mut shown),
        }
    }
    close(&mut notifier, &mut shown);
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

fn close(notifier: &mut Option<Notifier>, shown: &mut Option<Id>) {
    if let (Some(mut n), Some(id)) = (notifier.take(), shown.take())
        && let Err(e) = n.close(id)
    {
        crate::log::append(&format!("Desktop notification could not be closed: {e}"));
    }
}

impl App {
    pub(super) fn allows_notices(&self) -> bool {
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
        for notice in self.notices.observe(now, self.allows_notices(), observed) {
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
        app.notification_delivery.queue(Notice::EffectStopped);
        app.show_window();
        let Command::Show { background, .. } = rx.try_recv().unwrap() else {
            panic!("expected a queued notice")
        };
        assert_eq!(background.strong_count(), 0);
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
        delivery.wait_until(Instant::now());
        assert!(tx.send(()).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn the_toast_icon_is_written_once() {
        let path =
            std::env::temp_dir().join(format!("mdmix-notice-icon-{}.png", std::process::id()));
        icon_at(&path).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            include_bytes!("../../assets/linux/g6-gui.png")
        );
        std::fs::write(&path, b"existing icon").unwrap();
        icon_at(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"existing icon");
        std::fs::remove_file(path).unwrap();
    }
}
