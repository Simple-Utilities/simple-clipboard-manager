//! The part that runs in the user's session.

use common::hook::{self, Handler};
use common::{keys, target::is_elevated, wide};
use common::{APP_WINDOW, HELPER_WINDOW, KEY_PROPERTY, WM_HELPER_PASTE, WM_HELPER_QUIT};
use std::cell::Cell;
use std::sync::Mutex;
use std::{io, mem::zeroed, ptr::null, ptr::null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// How long after Win + V an item can still be pasted.
const TICKET_MS: u64 = 2 * 60 * 1000;
/// How long to stay after the last administrator window was in front.
const IDLE_MS: u64 = 60 * 1000;

/// Permission for one paste, given by a real Win + V over an administrator window.
#[derive(Clone, Copy)]
struct Ticket {
    window: usize,
    at: u64,
}

static TICKET: Mutex<Option<Ticket>> = Mutex::new(None);

impl Ticket {
    fn valid(&self, now: u64) -> bool {
        now.saturating_sub(self.at) <= TICKET_MS
    }
}

/// Uses up the ticket. True only if it is recent and for the same window.
fn redeem(ticket: &mut Option<Ticket>, window: usize, now: u64) -> bool {
    ticket.take().is_some_and(|t| t.window == window && t.valid(now))
}

fn ticket() -> std::sync::MutexGuard<'static, Option<Ticket>> {
    TICKET.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> u64 {
    unsafe { GetTickCount64() }
}

fn app_window() -> HWND {
    unsafe { FindWindowW(wide(APP_WINDOW).as_ptr(), null()) }
}

fn private_key() -> VIRTUAL_KEY {
    let app = app_window();
    if app.is_null() {
        return 0;
    }
    let key = unsafe { GetPropW(app, wide(KEY_PROPERTY).as_ptr()) } as usize as VIRTUAL_KEY;
    // Never send anything but one of the agreed codes.
    if hook::PRIVATE_KEYS.contains(&key) { key } else { 0 }
}

/// The app handles ordinary windows itself; only administrator windows are ours.
fn wants(flags: u32) -> bool {
    let window = unsafe { GetForegroundWindow() };
    if flags & LLKHF_LOWER_IL_INJECTED != 0 || !is_elevated(window) {
        return false;
    }
    *ticket() = Some(Ticket { window: window as usize, at: now() });
    true
}

thread_local! {
    static LAST_USED: Cell<u64> = const { Cell::new(0) };
}

pub fn run() -> io::Result<()> {
    unsafe {
        let mutex = CreateMutexW(null(), 0, wide("Local\\SimpleClipboardManagerHelper").as_ptr());
        if mutex.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            return Err(io::Error::last_os_error());
        }
        let instance = GetModuleHandleW(null());
        let class = wide(HELPER_WINDOW);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let window = CreateWindowExW(
            0, class.as_ptr(), null(), 0, 0, 0, 0, 0,
            HWND_MESSAGE, null_mut(), instance, null(),
        );
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        // The app has fewer rights, so Windows blocks its messages unless allowed one by one.
        for message in [WM_HELPER_PASTE, WM_HELPER_QUIT] {
            if ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, null_mut()) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        LAST_USED.set(now());
        hook::start(Handler { wants, private_key })?;
        SetTimer(window, 1, 1000, None);
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HELPER_PASTE => {
            if redeem(&mut ticket(), wp, now()) {
                keys::paste_into(wp as HWND);
            }
        }
        WM_TIMER => {
            let waiting = ticket().is_some_and(|t| t.valid(now()));
            if waiting || is_elevated(GetForegroundWindow()) {
                LAST_USED.set(now());
            }
            if app_window().is_null() || now() - LAST_USED.get() > IDLE_MS {
                PostQuitMessage(0);
            }
        }
        WM_HELPER_QUIT => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_paste_per_key_press() {
        let mut t = Some(Ticket { window: 7, at: 1000 });
        assert!(redeem(&mut t, 7, 5000));
        assert!(!redeem(&mut t, 7, 5000));
        assert!(!redeem(&mut None, 7, 5000));
    }

    #[test]
    fn only_the_same_window_and_only_for_two_minutes() {
        assert!(!redeem(&mut Some(Ticket { window: 7, at: 1000 }), 8, 1001));
        assert!(redeem(&mut Some(Ticket { window: 7, at: 1000 }), 7, 1000 + TICKET_MS));
        assert!(!redeem(&mut Some(Ticket { window: 7, at: 1000 }), 7, 1001 + TICKET_MS));
        // A wrong request also uses the ticket up.
        let mut t = Some(Ticket { window: 7, at: 0 });
        assert!(!redeem(&mut t, 8, 1) && t.is_none());
    }
}
