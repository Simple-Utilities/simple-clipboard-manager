//! Catches Win + V before Windows does.
//!
//! The hook only checks for that one combination; it stores no keys. It swallows V and
//! sends an unassigned key code instead, which the app has registered as its hotkey.
//! Receiving a hotkey gives the window the right to take focus, and the extra key stops the
//! Start menu opening.

use crate::keys::{self, is_down};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{mpsc, OnceLock};
use std::{io, mem::zeroed, ptr::null, ptr::null_mut, thread};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Codes that no key or Windows shortcut uses, tried in this order. Function keys are not
/// safe here: Win + F18 to F20, for example, are pen-button shortcuts.
pub const PRIVATE_KEYS: [VIRTUAL_KEY; 4] = [0x97, 0x98, 0x99, 0x9A];

const SEND_HOTKEY: u32 = WM_APP;
const RENEW: u32 = WM_APP + 1;
const RENEW_EVERY_MS: u32 = 5 * 60 * 1000;

pub struct Handler {
    /// Decides whether to take this Win + V. Gets the event's `LLKHF_` flags.
    pub wants: fn(u32) -> bool,
    /// The private key to send, or 0 if the app is not running.
    pub private_key: fn() -> VIRTUAL_KEY,
}

static HANDLER: OnceLock<Handler> = OnceLock::new();
static THREAD: AtomicU32 = AtomicU32::new(0);
static SWALLOWED: AtomicBool = AtomicBool::new(false);

/// Runs the hook on its own thread, so that a busy window never delays typing.
pub fn start(handler: Handler) -> io::Result<()> {
    HANDLER.set(handler).map_err(|_| io::Error::other("the hook is already running"))?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || unsafe {
        let mut hook = set();
        if hook.is_null() {
            let _ = tx.send(Err(io::Error::last_os_error()));
            return;
        }
        THREAD.store(GetCurrentThreadId(), Relaxed);
        SetTimer(null_mut(), 0, RENEW_EVERY_MS, None);
        let _ = tx.send(Ok(()));
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            match msg.message {
                SEND_HOTKEY => keys::send(&[msg.wParam as VIRTUAL_KEY]),
                // Windows drops a hook that once answered too slowly, without saying so.
                RENEW | WM_TIMER => {
                    let new = set();
                    if !new.is_null() {
                        UnhookWindowsHookEx(hook);
                        hook = new;
                    }
                }
                _ => {}
            }
        }
    });
    rx.recv().map_err(io::Error::other)?
}

/// Sets the hook again, for example after the PC wakes up.
pub fn renew() {
    unsafe { PostThreadMessageW(THREAD.load(Relaxed), RENEW, 0, 0) };
}

fn set() -> HHOOK {
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), GetModuleHandleW(null()), 0) }
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = &*(lparam as *const KBDLLHOOKSTRUCT);
        if key.vkCode == VK_V as u32 && take(key, wparam as u32) {
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

/// Returns true if this V key event belongs to us.
fn take(key: &KBDLLHOOKSTRUCT, message: u32) -> bool {
    if matches!(message, WM_KEYUP | WM_SYSKEYUP) {
        return SWALLOWED.swap(false, Relaxed);
    }
    let win = is_down(VK_LWIN) || is_down(VK_RWIN);
    if !win || is_down(VK_CONTROL) || is_down(VK_SHIFT) || is_down(VK_MENU) {
        return false;
    }
    // Holding V down repeats it; act on the first press only.
    if SWALLOWED.load(Relaxed) {
        return true;
    }
    let Some(handler) = HANDLER.get() else { return false };
    let private_key = (handler.private_key)();
    if private_key == 0 || !(handler.wants)(key.flags) {
        return false;
    }
    SWALLOWED.store(true, Relaxed);
    unsafe { PostThreadMessageW(GetCurrentThreadId(), SEND_HOTKEY, private_key as usize, 0) };
    true
}
