//! Windows glue for [`crate::desktop`]: the tray icon. It lives on a thread of its own with a hidden window (never
//! shown) that receives its clicks; nothing here touches the app's own window.

#![deny(unsafe_op_in_unsafe_fn)]

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, KillTimer, LR_DEFAULTCOLOR, MF_SEPARATOR,
    MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SM_CXICON, SM_CXSMICON, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SendMessageW,
    SetForegroundWindow, SetTimer, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_COPYDATA, WM_DESTROY, WM_LBUTTONUP,
    WM_NULL, WM_RBUTTONUP, WM_SETICON, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};

use crate::desktop::{TrayEvent, icon_image_for};

const TRAY_MESSAGE: u32 = WM_APP + 1;
/// Sent by [`TrayThread::recheck`]: try the icon again now (unless it is shown) and answer whether it is shown.
const RECHECK_MESSAGE: u32 = WM_APP + 2;
const MENU_SPEAKERS: usize = 1;
const MENU_HEADPHONES: usize = 2;
const MENU_OPEN: usize = 3;
const MENU_QUIT: usize = 4;
const TRAY_CLASS: PCWSTR = w!("g6-gui-tray");

/// What the icon's clicks are handed to.
type Handler = Box<dyn Fn(TrayEvent) + Send>;

thread_local! {
    /// The tray thread's handler (the window procedure runs on that thread).
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
    /// The icon as it is added, to add again when Explorer restarts ("TaskbarCreated").
    static ICON: RefCell<Option<NOTIFYICONDATAW>> = const { RefCell::new(None) };
    /// Whether the icon is in the notification area now; shared with [`TrayThread::icon_shown`].
    static SHOWN: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    /// The app is quitting and takes no second start's hand-over; shared with [`TrayThread::refuse_handovers`].
    static REFUSING: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    /// A refusal was said already (once per run of failures, not every retry).
    static REFUSAL_SAID: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The message Explorer broadcasts when the taskbar is made again (0 until registered).
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// The timer that tries the icon again while Explorer won't take it, and how often.
const RETRY_TIMER: usize = 1;
const RETRY_MS: u32 = 2000;

/// Adds the icon once (or, when it is there already, updates it). When Explorer won't take it (right after sign-in it may not be ready yet), the retry timer
/// tries again every [`RETRY_MS`], and "TaskbarCreated" tries at once; the window and its thread stay either way.
fn add_icon(hwnd: HWND) {
    let mut errors = (0, 0);
    let added = ICON.with(|i| {
        i.borrow().as_ref().is_some_and(|nid| {
            // SAFETY: a fully filled NOTIFYICONDATAW for our own window. An icon of ours that is already there
            // (NIM_ADD refuses a second one) takes NIM_MODIFY and counts as shown.
            unsafe {
                if Shell_NotifyIconW(NIM_ADD, nid).as_bool() {
                    return true;
                }
                errors.0 = GetLastError().0;
                if Shell_NotifyIconW(NIM_MODIFY, nid).as_bool() {
                    return true;
                }
                errors.1 = GetLastError().0;
                false
            }
        })
    });
    if !added && !REFUSAL_SAID.replace(true) {
        emit(TrayEvent::IconRefused {
            add: errors.0,
            modify: errors.1,
        });
    }
    if added {
        REFUSAL_SAID.set(false);
    }
    let was = SHOWN.with(|s| {
        s.borrow()
            .as_ref()
            .is_some_and(|s| s.swap(added, Ordering::SeqCst))
    });
    if added && !was {
        emit(TrayEvent::IconShown);
    }
    // SAFETY: a timer of our own window, on its thread; setting it again just resets it.
    unsafe {
        if added {
            let _ = KillTimer(Some(hwnd), RETRY_TIMER);
        } else {
            SetTimer(Some(hwnd), RETRY_TIMER, RETRY_MS, None);
        }
    }
}

fn icon_shown() -> bool {
    SHOWN.with(|s| {
        s.borrow()
            .as_ref()
            .is_some_and(|s| s.load(Ordering::SeqCst))
    })
}

fn refusing() -> bool {
    REFUSING.with(|r| {
        r.borrow()
            .as_ref()
            .is_some_and(|r| r.load(Ordering::SeqCst))
    })
}

fn emit(e: TrayEvent) {
    HANDLER.with(|h| {
        if let Some(f) = h.borrow().as_ref() {
            f(e);
        }
    });
}

fn show_menu(hwnd: HWND) {
    // SAFETY: a popup menu made, shown and destroyed on this thread, owned by our message-only window, which is
    // brought to the foreground first so the menu closes when the user clicks elsewhere.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, MENU_SPEAKERS, w!("Speakers"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_HEADPHONES, w!("Headphones"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        // Microsoft's advice for a tray menu: a message after it, so a second click opens it again.
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        match cmd.0 as usize {
            MENU_SPEAKERS => emit(TrayEvent::Output(0)),
            MENU_HEADPHONES => emit(TrayEvent::Output(1)),
            MENU_OPEN => emit(TrayEvent::Open),
            MENU_QUIT => emit(TrayEvent::Quit),
            _ => {}
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let created = TASKBAR_CREATED.load(Ordering::Relaxed);
    if created != 0 && msg == created {
        // Explorer started again: its tray holds none of the old icons
        add_icon(hwnd);
        return LRESULT(0);
    }
    match msg {
        WM_TIMER if wparam.0 == RETRY_TIMER => {
            if icon_shown() {
                // SAFETY: our own window's timer.
                let _ = unsafe { KillTimer(Some(hwnd), RETRY_TIMER) };
            } else {
                add_icon(hwnd);
            }
            LRESULT(0)
        }
        RECHECK_MESSAGE => {
            if !icon_shown() {
                add_icon(hwnd);
            }
            LRESULT(isize::from(icon_shown()))
        }
        TRAY_MESSAGE => {
            match lparam.0 as u32 {
                WM_LBUTTONUP => emit(TrayEvent::Toggle),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        // Another copy was started: it hands over its (unused) command line, and this one comes to the front; a
        // quitting one answers 0, and the other waits for it to go.
        WM_COPYDATA => {
            // SAFETY: `msg` and `lparam` are the ones this procedure was called with.
            if unsafe {
                mdshared_app::single_mutex::received(crate::desktop::INSTANCE_ID, msg, lparam.0)
            }
            .is_some()
            {
                if refusing() {
                    return LRESULT(0);
                }
                emit(TrayEvent::HandOver);
                LRESULT(1)
            } else {
                // SAFETY: the default handling of a message of our window.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_CLOSE => {
            // SAFETY: our own window, on its own thread.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: the default handling of every other message of our window.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// An icon of `ico` at `size` px, or `None`.
fn icon_of(ico: &[u8], size: u32) -> Option<HICON> {
    let (off, len) = icon_image_for(ico, size)?;
    // SAFETY: the image bytes are read during the call only.
    unsafe {
        CreateIconFromResourceEx(
            &ico[off..off + len],
            true,
            0x0003_0000,
            size as i32,
            size as i32,
            LR_DEFAULTCOLOR,
        )
    }
    .ok()
}

pub fn set_window_icon(hwnd: isize, ico: &'static [u8]) {
    // SAFETY: plain metric queries; WM_SETICON hands our icons to the window, which keeps them for its life (made
    // once per window, never destroyed while it is there).
    unsafe {
        let small = GetSystemMetrics(SM_CXSMICON).max(16) as u32;
        let big = GetSystemMetrics(SM_CXICON).max(32) as u32;
        let h = HWND(hwnd as *mut std::ffi::c_void);
        for (kind, size) in [(ICON_SMALL, small), (ICON_BIG, big)] {
            if let Some(icon) = icon_of(ico, size) {
                SendMessageW(
                    h,
                    WM_SETICON,
                    Some(WPARAM(kind as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
            }
        }
    }
}

/// The icon's thread and its window (as a number: a window handle isn't `Send`).
pub struct TrayThread {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
    /// Disconnected once the icon's thread has ended (its sender is dropped as the thread returns or unwinds).
    done: Option<mpsc::Receiver<()>>,
    shown: Arc<AtomicBool>,
    refusing: Arc<AtomicBool>,
}

/// How long `recheck` waits for the icon's thread to answer.
const RECHECK_WAIT_MS: u32 = 500;
/// How long `stop` waits for the icon's thread to end, as `Worker::stop` bounds its wait.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Joins `thread` if `done` says it ended within `wait`; otherwise leaves it running (detached) and says false.
fn join_within(
    thread: JoinHandle<()>,
    done: &mpsc::Receiver<()>,
    wait: std::time::Duration,
) -> bool {
    match done.recv_timeout(wait) {
        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = thread.join();
            true
        }
        Err(mpsc::RecvTimeoutError::Timeout) => false,
    }
}

impl TrayThread {
    pub fn start(ico: &'static [u8], tip: &str, handler: Handler) -> Option<TrayThread> {
        // The notification area's icon size on this system (and its DPI, as this process sees it).
        // SAFETY: a plain query.
        let small = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
        let (off, len) = icon_image_for(ico, small)?;
        let tip: Vec<u16> = tip.encode_utf16().take(127).collect();
        let (tx, rx) = mpsc::channel::<Option<isize>>();
        let shown = Arc::new(AtomicBool::new(false));
        let shown_here = Arc::clone(&shown);
        let refusing = Arc::new(AtomicBool::new(false));
        let refusing_here = Arc::clone(&refusing);
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("g6-tray".into())
            .spawn(move || {
                // dropped as the thread ends, which tells `stop` it may join
                let _done = done_tx;
                HANDLER.with(|h| *h.borrow_mut() = Some(handler));
                SHOWN.with(|s| *s.borrow_mut() = Some(shown_here));
                REFUSING.with(|r| *r.borrow_mut() = Some(refusing_here));
                // SAFETY: a window class and a message-only window of our own on this thread; the icon is made from
                // the image bytes (which are 'static) and destroyed after the icon is taken out of the tray; the
                // NOTIFYICONDATAW is filled in full before each call.
                unsafe {
                    let Ok(module) = GetModuleHandleW(None) else {
                        let _ = tx.send(None);
                        return;
                    };
                    let class = WNDCLASSW {
                        lpfnWndProc: Some(wndproc),
                        hInstance: module.into(),
                        lpszClassName: TRAY_CLASS,
                        ..Default::default()
                    };
                    RegisterClassW(&class);
                    TASKBAR_CREATED.store(
                        RegisterWindowMessageW(w!("TaskbarCreated")),
                        Ordering::Relaxed,
                    );
                    let hwnd = match CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        TRAY_CLASS,
                        w!("g6-gui tray"),
                        // A hidden top-level window (never shown): a message-only one would not hear
                        // Explorer's "TaskbarCreated" broadcast.
                        WS_OVERLAPPED,
                        0,
                        0,
                        0,
                        0,
                        None,
                        None,
                        Some(module.into()),
                        None,
                    ) {
                        Ok(h) => h,
                        Err(_) => {
                            let _ = tx.send(None);
                            return;
                        }
                    };
                    let icon: HICON = match CreateIconFromResourceEx(
                        &ico[off..off + len],
                        true,
                        0x0003_0000,
                        small as i32,
                        small as i32,
                        LR_DEFAULTCOLOR,
                    ) {
                        Ok(i) => i,
                        Err(_) => {
                            let _ = DestroyWindow(hwnd);
                            let _ = tx.send(None);
                            return;
                        }
                    };
                    let mut nid = NOTIFYICONDATAW {
                        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                        hWnd: hwnd,
                        uID: 1,
                        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                        uCallbackMessage: TRAY_MESSAGE,
                        hIcon: icon,
                        ..Default::default()
                    };
                    nid.szTip[..tip.len()].copy_from_slice(&tip);
                    ICON.with(|i| *i.borrow_mut() = Some(nid));
                    // the caller hears back at once; an icon Explorer doesn't take yet is retried from the loop
                    let _ = tx.send(Some(hwnd.0 as isize));
                    add_icon(hwnd);
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                    let _ = DestroyIcon(icon);
                }
            })
            .ok()?;
        match rx.recv() {
            Ok(Some(hwnd)) => Some(TrayThread {
                hwnd,
                thread: Some(thread),
                done: Some(done_rx),
                shown,
                refusing,
            }),
            _ => {
                let _ = thread.join();
                None
            }
        }
    }

    /// The icon's hidden window, which hears a second copy's hand-over.
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    /// Answers every later hand-over with a refusal.
    pub fn refuse_handovers(&self) {
        self.refusing.store(true, Ordering::SeqCst);
    }

    /// Whether the icon is in the notification area now. False while Explorer won't take it yet; it is retried
    /// every few seconds and when Explorer (re)starts.
    pub fn icon_shown(&self) -> bool {
        self.shown.load(Ordering::SeqCst)
    }

    /// Tries the icon again at once (unless it is shown) and says whether it is shown now. Waits for the icon's
    /// thread to answer, but not past a short timeout nor for a hung thread.
    pub fn recheck(&self) -> bool {
        let mut answer: usize = 0;
        // SAFETY: a message to the icon's window, handled on its own thread; `answer` outlives the call. A window
        // that is gone, hung or slower than the timeout makes the call return 0.
        let sent = unsafe {
            SendMessageTimeoutW(
                HWND(self.hwnd as *mut std::ffi::c_void),
                RECHECK_MESSAGE,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                RECHECK_WAIT_MS,
                Some(&mut answer),
            )
        };
        (sent.0 != 0 && answer != 0) || self.icon_shown()
    }

    pub fn stop(&mut self) {
        // SAFETY: posts a message to the icon's window, which belongs to its thread; a window that is already gone
        // just makes the post fail.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(self.hwnd as *mut std::ffi::c_void)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            )
        };
        // A bounded wait: a thread that does not end in time is left to end on its own.
        if let (Some(t), Some(done)) = (self.thread.take(), self.done.take()) {
            join_within(t, &done, STOP_WAIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_thread_that_ends_is_joined() {
        let (tx, rx) = mpsc::channel::<()>();
        let t = std::thread::spawn(move || drop(tx));
        assert!(join_within(t, &rx, Duration::from_secs(5)));
    }

    #[test]
    fn a_thread_that_does_not_end_is_not_waited_for() {
        let (tx, rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let t = std::thread::spawn(move || {
            let _ = go_rx.recv();
            drop(tx);
        });
        let start = Instant::now();
        assert!(!join_within(t, &rx, Duration::from_millis(50)));
        assert!(start.elapsed() < Duration::from_secs(2));
        let _ = go_tx.send(());
    }

    /// The icon's window procedure takes a second start's hand-over and tells the app, until the app quits: then it
    /// answers that it didn't, and says nothing. The window here is a message-only one, with no icon.
    #[test]
    fn a_quitting_copy_refuses_a_hand_over() {
        use crate::desktop::INSTANCE_ID;
        use windows::Win32::UI::WindowsAndMessaging::HWND_MESSAGE;
        let refusing = Arc::new(AtomicBool::new(false));
        let (here, (ready, hwnd), (said, events)) =
            (Arc::clone(&refusing), mpsc::channel(), mpsc::channel());
        let t = std::thread::spawn(move || {
            HANDLER.with(|h| {
                *h.borrow_mut() = Some(Box::new(move |e| {
                    let _ = said.send(e);
                }));
            });
            REFUSING.with(|r| *r.borrow_mut() = Some(here));
            // SAFETY: a window class and a message-only window of this thread's own, whose messages it dispatches
            // until the window is closed.
            unsafe {
                let module = GetModuleHandleW(None).expect("this module");
                let class = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: module.into(),
                    lpszClassName: w!("g6-gui-handover-test"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let window = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class.lpszClassName,
                    w!("test"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    Some(module.into()),
                    None,
                )
                .expect("a window");
                let _ = ready.send(window.0 as isize);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
        });
        let window = hwnd.recv().expect("the window");
        let send = || mdshared_app::single_mutex::send(INSTANCE_ID, window, &[]);
        assert!(send(), "taken");
        assert_eq!(events.try_recv(), Ok(TrayEvent::HandOver));
        refusing.store(true, Ordering::SeqCst);
        assert!(!send(), "refused");
        assert!(events.try_recv().is_err(), "and not told of");
        // SAFETY: asks the test's own window to close.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(window as *mut std::ffi::c_void)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            )
        };
        t.join().expect("ends");
    }
}
