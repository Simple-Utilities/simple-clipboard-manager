//! Reading and sending keys.

use std::{mem::size_of, mem::zeroed, thread, time::Duration};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsWindow, SetForegroundWindow,
};

pub fn is_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}

/// Presses the keys in order, then releases them in reverse.
pub fn send(keys: &[VIRTUAL_KEY]) {
    let event = |key: VIRTUAL_KEY, flags| unsafe {
        let mut input: INPUT = zeroed();
        input.r#type = INPUT_KEYBOARD;
        input.Anonymous.ki.wVk = key;
        input.Anonymous.ki.dwFlags = flags;
        input
    };
    let down = keys.iter().map(|k| event(*k, 0));
    let up = keys.iter().rev().map(|k| event(*k, KEYEVENTF_KEYUP));
    let inputs: Vec<INPUT> = down.chain(up).collect();
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
}

/// Returns to `target` and presses Ctrl + V there. The item must already be on the
/// clipboard. If the window cannot be reached, nothing is typed.
pub fn paste_into(target: HWND) {
    unsafe {
        if target.is_null() || IsWindow(target) == 0 {
            return;
        }
        SetForegroundWindow(target);
        // Keys still held would change what Ctrl + V means.
        let held = [VK_LWIN, VK_RWIN, VK_CONTROL, VK_SHIFT, VK_MENU, VK_RETURN, VK_LBUTTON];
        for _ in 0..150 {
            if GetForegroundWindow() == target && !held.iter().any(|k| is_down(*k)) {
                thread::sleep(Duration::from_millis(30));
                send(&[VK_CONTROL, VK_V]);
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}
