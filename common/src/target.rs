//! Tells whether a window belongs to a program running as administrator.

use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::SystemServices::SECURITY_MANDATORY_HIGH_RID;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub fn is_elevated(window: HWND) -> bool {
    if window.is_null() {
        return false;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    // An ordinary program may not look inside an administrator's one, so a refusal is a yes.
    match integrity(pid) {
        Ok(level) => level >= SECURITY_MANDATORY_HIGH_RID as u32,
        Err(e) => e == ERROR_ACCESS_DENIED,
    }
}

fn integrity(pid: u32) -> Result<u32, WIN32_ERROR> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(GetLastError());
        }
        let process = Handle(process);
        let mut token = null_mut();
        if OpenProcessToken(process.0, TOKEN_QUERY, &mut token) == 0 {
            return Err(GetLastError());
        }
        let token = Handle(token);
        // A TOKEN_MANDATORY_LABEL followed by its SID; u64 for alignment.
        let mut buf = [0u64; 16];
        let mut len = 0;
        let p = buf.as_mut_ptr();
        let size = (buf.len() * size_of::<u64>()) as u32;
        if GetTokenInformation(token.0, TokenIntegrityLevel, p as _, size, &mut len) == 0 {
            return Err(GetLastError());
        }
        let sid = (*(p as *const TOKEN_MANDATORY_LABEL)).Label.Sid;
        let last = *GetSidSubAuthorityCount(sid) as u32 - 1;
        Ok(*GetSidSubAuthority(sid, last))
    }
}
