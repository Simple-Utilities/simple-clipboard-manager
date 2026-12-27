//! Code shared by the app, its helper for administrator windows, and setup.

// Window handles are plain identifiers here; Windows checks them and nothing dereferences them.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub mod hook;
pub mod keys;
pub mod target;

use windows_sys::Win32::UI::WindowsAndMessaging::WM_APP;

pub const APP_EXE: &str = "simple-clipboard-manager.exe";
pub const HELPER_EXE: &str = "simple-clipboard-manager-helper.exe";
/// The Task Scheduler entry that starts the helper.
pub const HELPER_TASK: &str = "Simple Clipboard Manager Helper";

pub const APP_WINDOW: &str = "SimpleClipboardManagerWindow";
pub const HELPER_WINDOW: &str = "SimpleClipboardManagerHelper";
/// Property on the app's window: the private key code it registered as its hotkey.
pub const KEY_PROPERTY: &str = "SimpleClipboardManagerKey";

/// App to helper: paste into the window given in `wParam`.
pub const WM_HELPER_PASTE: u32 = WM_APP + 10;
/// App to helper: close, because the entry was removed or disabled.
pub const WM_HELPER_QUIT: u32 = WM_APP + 11;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
