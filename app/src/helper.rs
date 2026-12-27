//! Starts the helper for administrator windows, through its Task Scheduler entry.
//!
//! If the entry is missing or disabled, nothing happens and those windows are not supported.

use common::{target::is_elevated, wide, HELPER_TASK, HELPER_WINDOW, WM_HELPER_QUIT};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};
use std::{mem::zeroed, ptr::null, ptr::null_mut};
use windows::core::BSTR;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::TaskScheduler::{IRegisteredTask, ITaskService, TaskScheduler};
use windows::Win32::System::Variant::VARIANT;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static THREAD: AtomicU32 = AtomicU32::new(0);

/// The helper's hidden window, or null if it is not running.
pub fn window() -> HWND {
    unsafe { FindWindowExW(HWND_MESSAGE, null_mut(), wide(HELPER_WINDOW).as_ptr(), null()) }
}

fn entry() -> windows::core::Result<IRegisteredTask> {
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        service.Connect(&none, &none, &none, &none)?;
        service.GetFolder(&BSTR::from("\\"))?.GetTask(&BSTR::from(HELPER_TASK))
    }
}

fn enabled() -> bool {
    entry().and_then(|e| unsafe { e.Enabled() }).is_ok_and(|on| on.as_bool())
}

fn start() -> bool {
    enabled() && entry().and_then(|e| unsafe { e.Run(&VARIANT::default()) }).is_ok()
}

/// Runs for as long as the app does. Looks whenever another window comes to the front, and
/// every 2 seconds in case the helper ended while an administrator window stays there.
pub fn keep_available() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        THREAD.store(GetCurrentThreadId(), Relaxed);
        let event = EVENT_SYSTEM_FOREGROUND;
        SetWinEventHook(event, event, null_mut(), Some(on_front), 0, 0, WINEVENT_OUTOFCONTEXT);
        SetTimer(null_mut(), 0, 2000, None);

        let mut next_start = Instant::now();
        let mut next_check = Instant::now();
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if !matches!(msg.message, WM_TIMER | WM_APP) {
                DispatchMessageW(&msg);
                continue;
            }
            let (now, helper) = (Instant::now(), window());
            if !helper.is_null() {
                if now >= next_check {
                    next_check = now + Duration::from_secs(20);
                    if !enabled() {
                        PostMessageW(helper, WM_HELPER_QUIT, 0, 0);
                    }
                }
            } else if now >= next_start && is_elevated(GetForegroundWindow()) {
                let wait = if start() { 3 } else { 15 };
                next_start = now + Duration::from_secs(wait);
            }
        }
    }
}

unsafe extern "system" fn on_front(
    _: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32,
) {
    PostThreadMessageW(THREAD.load(Relaxed), WM_APP, 0, 0);
}
