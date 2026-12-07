//! Windows glue for [`crate::desktop`]: the Run key and the tray icon. The icon lives on a thread of its own with a
//! hidden window (never shown) that receives its clicks; nothing here touches the app's own window.

#![deny(unsafe_op_in_unsafe_fn)]

use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteValueW,
    RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, MSG,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXICON, SM_CXSMICON,
    SendMessageW, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP,
    WM_NULL, WM_RBUTTONUP, WM_SETICON, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::desktop::{AUTOSTART_NAME, TrayEvent, icon_image_for};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const TRAY_MESSAGE: u32 = WM_APP + 1;
const MENU_SPEAKERS: usize = 1;
const MENU_HEADPHONES: usize = 2;
const MENU_OPEN: usize = 3;
const MENU_QUIT: usize = 4;
/// Another copy asks this one to come to the front.
const SHOW_MESSAGE: u32 = WM_APP + 2;
const TRAY_CLASS: PCWSTR = w!("g6-gui-tray");

pub fn claim_single_instance(window_title: &str) -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, SW_RESTORE, ShowWindow};
    let name = HSTRING::from(crate::desktop::INSTANCE_MUTEX);
    // SAFETY: creates (or opens) a named mutex; the handle is kept open for the whole process on purpose, so the
    // name stays taken until it ends. GetLastError is read right after the call.
    let (handle, existed) = unsafe {
        let h = CreateMutexW(None, false, &name);
        (h, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    if !existed {
        // a failure to make it at all is no reason not to run
        std::mem::forget(handle);
        return true;
    }
    // SAFETY: looks up the other copy's windows by class and title, and posts to or raises them; a window that
    // went meanwhile just makes the call fail.
    unsafe {
        if let Ok(tray) = FindWindowW(TRAY_CLASS, PCWSTR::null()) {
            let _ = PostMessageW(Some(tray), SHOW_MESSAGE, WPARAM(0), LPARAM(0));
        } else if let Ok(w) = FindWindowW(PCWSTR::null(), &HSTRING::from(window_title)) {
            if IsIconic(w).as_bool() {
                let _ = ShowWindow(w, SW_RESTORE);
            }
            let _ = SetForegroundWindow(w);
        }
    }
    false
}

pub fn autostart_value() -> Option<String> {
    let name = HSTRING::from(AUTOSTART_NAME);
    let mut buf = [0u16; 1024];
    let mut len = std::mem::size_of_val(&buf) as u32;
    // SAFETY: reads a string value into our buffer, whose size in bytes we pass; Windows writes at most that.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if r.is_err() {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

pub fn set_autostart(command: Option<&str>) -> Result<(), String> {
    let mut key = HKEY::default();
    // SAFETY: opens our own user's Run key for writing; `key` is closed below.
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_SET_VALUE, &mut key) }
        .ok()
        .map_err(|e| format!("Windows' Run key could not be opened: {e}"))?;
    let name = HSTRING::from(AUTOSTART_NAME);
    let r = match command {
        Some(cmd) => {
            let wide: Vec<u16> = cmd.encode_utf16().chain(Some(0)).collect();
            // SAFETY: REG_SZ data is the NUL-terminated UTF-16 string, as bytes.
            let bytes =
                unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
            // SAFETY: `key` is open for writing; the name and data outlive the call.
            unsafe { RegSetValueExW(key, &name, None, REG_SZ, Some(bytes)) }
        }
        // SAFETY: as above; a value that isn't there is not an error for us.
        None => match unsafe { RegDeleteValueW(key, &name) } {
            e if e.0 == 2 => windows::Win32::Foundation::WIN32_ERROR(0),
            e => e,
        },
    };
    // SAFETY: closes the key opened above.
    let _ = unsafe { RegCloseKey(key) };
    r.ok()
        .map_err(|e| format!("Windows did not take the Start with Windows entry: {e}"))
}

/// What the icon's clicks are handed to.
type Handler = Box<dyn Fn(TrayEvent) + Send>;

thread_local! {
    /// The tray thread's handler (the window procedure runs on that thread).
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
    /// The icon as it was added, to add again when Explorer restarts ("TaskbarCreated").
    static ICON: RefCell<Option<NOTIFYICONDATAW>> = const { RefCell::new(None) };
}

/// The message Explorer broadcasts when the taskbar is made again (0 until registered).
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// Adds the icon, trying a few times: right after sign-in Explorer may not be ready yet.
fn add_icon(nid: &NOTIFYICONDATAW) -> bool {
    for _ in 0..10 {
        // SAFETY: a fully filled NOTIFYICONDATAW for our own window.
        if unsafe { Shell_NotifyIconW(NIM_ADD, nid) }.as_bool() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    false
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
        ICON.with(|i| {
            if let Some(nid) = i.borrow().as_ref() {
                add_icon(nid);
            }
        });
        return LRESULT(0);
    }
    match msg {
        TRAY_MESSAGE => {
            match lparam.0 as u32 {
                WM_LBUTTONUP => emit(TrayEvent::Toggle),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        SHOW_MESSAGE => {
            emit(TrayEvent::Open);
            LRESULT(0)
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
}

impl TrayThread {
    pub fn start(ico: &'static [u8], tip: &str, handler: Handler) -> Option<TrayThread> {
        // The notification area's icon size on this system (and its DPI, as this process sees it).
        // SAFETY: a plain query.
        let small = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
        let (off, len) = icon_image_for(ico, small)?;
        let tip: Vec<u16> = tip.encode_utf16().take(127).collect();
        let (tx, rx) = mpsc::channel::<Option<isize>>();
        let thread = std::thread::Builder::new()
            .name("g6-tray".into())
            .spawn(move || {
                HANDLER.with(|h| *h.borrow_mut() = Some(handler));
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
                    if !add_icon(&nid) {
                        let _ = DestroyIcon(icon);
                        let _ = DestroyWindow(hwnd);
                        let _ = tx.send(None);
                        return;
                    }
                    ICON.with(|i| *i.borrow_mut() = Some(nid));
                    let _ = tx.send(Some(hwnd.0 as isize));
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
            }),
            _ => {
                let _ = thread.join();
                None
            }
        }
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
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
