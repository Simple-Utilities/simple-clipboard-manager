//! Runs briefly in the background session and starts the helper where it is needed.

use common::{wide, APP_EXE, HELPER_EXE};
use std::path::{Path, PathBuf};
use std::{io, mem::size_of, mem::zeroed, ptr::null, ptr::null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::SystemServices::{SE_GROUP_INTEGRITY, MAXIMUM_ALLOWED};
use windows_sys::Win32::System::Threading::*;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn check(ok: windows_sys::core::BOOL) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Starts one helper in every session where the app runs without one. It takes no input,
/// so starting the entry can do nothing else.
pub fn start_where_needed() -> io::Result<()> {
    let me = std::env::current_exe()?;
    let have = sessions_running(&me)?;
    let mut result = Ok(());
    for session in sessions_running(&me.with_file_name(APP_EXE))? {
        if session != 0 && !have.contains(&session) {
            result = start_in(session, &me).and(result);
        }
    }
    result
}

/// Sessions in which this exact program file is running.
fn sessions_running(exe: &Path) -> io::Result<Vec<u32>> {
    let name = exe.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut sessions = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = Handle(snapshot);
        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot.0, &mut entry);
        while more != 0 {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            let found = String::from_utf16_lossy(&entry.szExeFile[..len]);
            let pid = entry.th32ProcessID;
            let mut session = 0;
            if found.eq_ignore_ascii_case(&name)
                && pid != GetCurrentProcessId()
                && path_of(pid).is_some_and(|p| same_path(&p, exe))
                && ProcessIdToSessionId(pid, &mut session) != 0
            {
                sessions.push(session);
            }
            more = Process32NextW(snapshot.0, &mut entry);
        }
    }
    Ok(sessions)
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

fn path_of(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let process = Handle(process);
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        if QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]).into())
    }
}

fn well_known(kind: WELL_KNOWN_SID_TYPE) -> io::Result<[u64; 9]> {
    let mut sid = [0u64; 9]; // SECURITY_MAX_SID_SIZE is 68 bytes.
    let mut size = size_of_val(&sid) as u32;
    check(unsafe { CreateWellKnownSid(kind, null_mut(), sid.as_mut_ptr() as _, &mut size) })?;
    Ok(sid)
}

/// Starts the helper in the session with every privilege removed, without the
/// Administrators group, and at the level of an administrator window instead of the system.
fn start_in(session: u32, exe: &Path) -> io::Result<()> {
    unsafe {
        let mut own = null_mut();
        check(OpenProcessToken(GetCurrentProcess(), MAXIMUM_ALLOWED, &mut own))?;
        let own = Handle(own);

        let mut admins = well_known(WinBuiltinAdministratorsSid)?;
        let disable = SID_AND_ATTRIBUTES { Sid: admins.as_mut_ptr() as _, Attributes: 0 };
        let mut limited = null_mut();
        let flags = DISABLE_MAX_PRIVILEGE;
        check(CreateRestrictedToken(
            own.0, flags, 1, &disable, 0, null(), 0, null(), &mut limited,
        ))?;
        let limited = Handle(limited);

        let id = &session as *const u32 as _;
        check(SetTokenInformation(limited.0, TokenSessionId, id, size_of::<u32>() as u32))?;
        let mut high = well_known(WinHighLabelSid)?;
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: high.as_mut_ptr() as _,
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        let size = size_of::<TOKEN_MANDATORY_LABEL>() as u32;
        check(SetTokenInformation(limited.0, TokenIntegrityLevel, &label as *const _ as _, size))?;

        let app = wide(&exe.display().to_string());
        let mut command = wide(&format!("\"{HELPER_EXE}\" --run"));
        let mut desktop = wide("winsta0\\default");
        let mut startup: STARTUPINFOW = zeroed();
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        startup.lpDesktop = desktop.as_mut_ptr();
        let mut info: PROCESS_INFORMATION = zeroed();
        check(CreateProcessAsUserW(
            limited.0, app.as_ptr(), command.as_mut_ptr(), null(), null(), 0,
            0, null(), null(), &startup, &mut info,
        ))?;
        CloseHandle(info.hThread);
        CloseHandle(info.hProcess);
        Ok(())
    }
}
