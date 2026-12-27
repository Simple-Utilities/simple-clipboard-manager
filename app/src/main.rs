//! Clipboard history on Win + V. Runs as a per-user Windows service, or with
//! `--console [data folder]` as an ordinary program for testing.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod clipboard;
mod helper;
mod history;
mod popup;
mod store;

use common::wide;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering::SeqCst};
use std::{ffi::c_void, io, slice};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::SystemServices::MAXIMUM_ALLOWED;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const SERVICE: &str = "SimpleClipboardManager";
static STATUS: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--console") {
        if let Err(e) = run(args.get(2).map(PathBuf::from), false) {
            tell(&format!("Simple Clipboard Manager could not start.\n\n{e}"));
            std::process::exit(1);
        }
        return;
    }
    let mut name = wide(SERVICE);
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: null_mut(), lpServiceProc: None },
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        tell("Simple Clipboard Manager runs as a service and starts when you sign in.\n\nPress Win + V to open it.");
    }
}

fn tell(text: &str) {
    let flags = MB_ICONINFORMATION | MB_SETFOREGROUND;
    unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide("Simple Clipboard Manager").as_ptr(), flags) };
}

fn run(data_dir: Option<PathBuf>, as_service: bool) -> io::Result<()> {
    unsafe {
        // One copy per signed-in session.
        let mutex = CreateMutexW(null(), 0, wide("Local\\SimpleClipboardManager").as_ptr());
        if mutex.is_null() {
            return Err(io::Error::last_os_error());
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Err(io::Error::other("It is already running."));
        }
    }
    let dir = match data_dir {
        Some(d) => d,
        None => roaming_app_data()?.join("SimpleClipboardManager"),
    };
    popup::run(dir, as_service)
}

fn roaming_app_data() -> io::Result<PathBuf> {
    unsafe {
        let mut p = null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, 0, null_mut(), &mut p);
        if hr < 0 {
            return Err(io::Error::from_raw_os_error(hr));
        }
        let len = (0..).take_while(|i| *p.add(*i) != 0).count();
        let path = String::from_utf16_lossy(slice::from_raw_parts(p, len));
        CoTaskMemFree(p as _);
        Ok(path.into())
    }
}

unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let handle = RegisterServiceCtrlHandlerExW(wide(SERVICE).as_ptr(), Some(on_control), null());
    if handle.is_null() {
        return;
    }
    STATUS.store(handle, SeqCst);
    report(SERVICE_RUNNING, 0);
    let result = use_visible_desktop().and_then(|_| run(None, true));
    // A code other than 0 makes Windows restart the service.
    let code = match result {
        Ok(()) => 0,
        Err(e) => e.raw_os_error().unwrap_or(ERROR_ALREADY_EXISTS as i32) as u32,
    };
    report(SERVICE_STOPPED, code);
}

/// Windows and the clipboard belong to a desktop, so make sure this is the user's own.
fn use_visible_desktop() -> io::Result<()> {
    unsafe {
        let station = OpenWindowStationW(wide("WinSta0").as_ptr(), 0, MAXIMUM_ALLOWED);
        if station.is_null() || SetProcessWindowStation(station) == 0 {
            return Err(io::Error::last_os_error());
        }
        let desktop = OpenDesktopW(wide("Default").as_ptr(), 0, 0, MAXIMUM_ALLOWED);
        if desktop.is_null() || SetThreadDesktop(desktop) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn report(state: SERVICE_STATUS_CURRENT_STATE, exit_code: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP } else { 0 },
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 0,
    };
    unsafe { SetServiceStatus(STATUS.load(SeqCst) as _, &status) };
}

unsafe extern "system" fn on_control(control: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    match control {
        SERVICE_CONTROL_STOP => {
            popup::request_quit();
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}
