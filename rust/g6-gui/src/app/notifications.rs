//! Deliver notices through the toolkit. Its pinned Linux backend can wait on D-Bus, so delivery
//! and cleanup run on their own thread. The window only receives click events.

use std::collections::HashMap;
use std::sync::{Arc, Weak, mpsc};

use mdshared_ui::notify::{Event, Id, Identity, Notification, Notifier};
use winit::event_loop::EventLoopProxy;

use super::{APP_ID, App, UserEvent};
use crate::notices::Notice;

// Keep this ID in step with the uninstaller. Both the installed and portable app use it.
const TOAST_ID: &str = "Kaan88.mdmix";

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
            match std::thread::Builder::new()
                .name("mdmix-notifications".into())
                .spawn(move || deliver(rx, wake, proxy))
            {
                Ok(_) => self.sender = Some(tx),
                Err(e) => {
                    crate::log::append(&format!("Desktop notifications could not start: {e}"));
                    return;
                }
            }
        }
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
}

fn deliver(
    rx: mpsc::Receiver<Command>,
    wake: Weak<mpsc::Sender<Command>>,
    proxy: EventLoopProxy<UserEvent>,
) {
    let identity = Identity {
        name: crate::APP_NAME,
        app_id: if cfg!(windows) { TOAST_ID } else { APP_ID },
        icon: None,
    };
    let mut notifier: Option<Notifier> = None;
    let mut shown = HashMap::<&'static str, Id>::new();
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
                let (tag, body) = match notice {
                    Notice::Output(output) => {
                        ("output", format!("The G6 switched to {}.", output.name()))
                    }
                    Notice::Connection(true) => ("connection", "The G6 connected again.".into()),
                    Notice::Connection(false) => ("connection", "The G6 was disconnected.".into()),
                    Notice::EffectStopped => (
                        "lighting",
                        "The lighting effect stopped because of an error.".into(),
                    ),
                };
                match n.show(&Notification::new(crate::APP_NAME, body).tagged(tag)) {
                    Ok(id) => {
                        shown.insert(tag, id);
                    }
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

fn close(notifier: &mut Option<Notifier>, shown: &mut HashMap<&'static str, Id>) {
    if let Some(mut n) = notifier.take() {
        for (_, id) in shown.drain() {
            if let Err(e) = n.close(id) {
                crate::log::append(&format!("Desktop notification could not be closed: {e}"));
            }
        }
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
                    .is_some_and(|w| w.is_minimized() == Some(true)))
    }

    pub(super) fn send_notice(&mut self, notice: Notice) {
        if let Some(proxy) = &self.jobs {
            self.notification_delivery.show(notice, proxy);
        }
    }

    pub(super) fn notification_clicked(&mut self, session: Weak<()>) {
        if session.strong_count() != 0 {
            self.show_window();
        }
    }
}
