//! The per-user service. Windows copies the template `SimpleClipboardManager` into an instance
//! named `SimpleClipboardManager_<id>` for each user at sign-in.

use common::wide;
use std::{ffi::c_void, io, mem::size_of, mem::zeroed, path::Path, ptr::null, ptr::null_mut, thread, time::Duration};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Services::*;

const NAME: &str = "SimpleClipboardManager";
const DISPLAY_NAME: &str = "Simple Clipboard Manager";

struct Handle(SC_HANDLE);

impl Handle {
    fn new(h: SC_HANDLE) -> io::Result<Self> {
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Handle(h))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager() -> io::Result<Handle> {
    Handle::new(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_ALL_ACCESS) })
}

/// Opens a service, or returns `None` if there is no such service.
fn open(manager: &Handle, name: &str) -> io::Result<Option<Handle>> {
    match Handle::new(unsafe { OpenServiceW(manager.0, wide(name).as_ptr(), SERVICE_ALL_ACCESS) }) {
        Ok(h) => Ok(Some(h)),
        Err(e) if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => Ok(None),
        Err(e) => Err(e),
    }
}

fn state(service: &Handle) -> io::Result<u32> {
    unsafe {
        let mut s: SERVICE_STATUS = zeroed();
        if QueryServiceStatus(service.0, &mut s) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(s.dwCurrentState)
    }
}

/// Names of the instances that Windows made for signed-in users.
fn instances() -> io::Result<Vec<String>> {
    let services = r"SYSTEM\CurrentControlSet\Services";
    let prefix = format!("{NAME}_").to_lowercase();
    let mut names = crate::registry::subkeys(services)?;
    names.retain(|n| n.to_lowercase().starts_with(&prefix));
    Ok(names)
}

/// Stops the service for every signed-in user.
pub fn stop_instances() -> io::Result<()> {
    let manager = manager()?;
    for name in instances()? {
        let Some(service) = open(&manager, &name)? else { continue };
        unsafe {
            let mut s: SERVICE_STATUS = zeroed();
            ControlService(service.0, SERVICE_CONTROL_STOP, &mut s);
        }
        for _ in 0..50 {
            if state(&service)? == SERVICE_STOPPED {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if state(&service)? != SERVICE_STOPPED {
            return Err(io::Error::other("The running clipboard service did not stop."));
        }
    }
    Ok(())
}

pub struct Started {
    pub running: usize,
    /// False if Windows did not accept the restart settings for an instance that already
    /// existed. It then gets them from the template at the next sign-in.
    pub recovery: bool,
}

/// Starts the service for every signed-in user. An instance that an administrator disabled
/// stays off.
pub fn start_instances() -> io::Result<Started> {
    let manager = manager()?;
    let mut started = Started { running: 0, recovery: true };
    for name in instances()? {
        let Some(service) = open(&manager, &name)? else { continue };
        started.recovery &= set_recovery(&service).is_ok() || has_recovery(&service);
        if unsafe { StartServiceW(service.0, 0, null()) } != 0 {
            started.running += 1;
            continue;
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_SERVICE_DISABLED as i32) {
            return Err(e);
        }
    }
    Ok(started)
}

/// Makes Windows restart the service 3 seconds after it crashes, is ended in Task Manager
/// or stops with an error. A single action applies to every failure, not only the first.
/// New instances inherit this from the template.
fn set_recovery(service: &Handle) -> io::Result<()> {
    let mut restart = SC_ACTION { Type: SC_ACTION_RESTART, Delay: 3000 };
    let actions = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 24 * 60 * 60,
        lpRebootMsg: null_mut(),
        lpCommand: null_mut(),
        cActions: 1,
        lpsaActions: &mut restart,
    };
    let errors_too = SERVICE_FAILURE_ACTIONS_FLAG { fFailureActionsOnNonCrashFailures: 1 };
    let settings = [
        (SERVICE_CONFIG_FAILURE_ACTIONS, &actions as *const _ as *const c_void),
        (SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, &errors_too as *const _ as *const c_void),
    ];
    for (kind, value) in settings {
        if unsafe { ChangeServiceConfig2W(service.0, kind, value) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Whether the service already has the settings from `set_recovery`.
fn has_recovery(service: &Handle) -> bool {
    // The list of actions follows the settings, so the buffer has room to spare.
    let mut buf = [0u64; 128];
    let mut read = |kind| unsafe {
        let (size, mut needed) = (size_of::<[u64; 128]>() as u32, 0);
        let p = buf.as_mut_ptr();
        (QueryServiceConfig2W(service.0, kind, p as *mut u8, size, &mut needed) != 0).then_some(p)
    };
    unsafe {
        let errors_too = read(SERVICE_CONFIG_FAILURE_ACTIONS_FLAG).is_some_and(|p| {
            (*(p as *const SERVICE_FAILURE_ACTIONS_FLAG)).fFailureActionsOnNonCrashFailures != 0
        });
        errors_too
            && read(SERVICE_CONFIG_FAILURE_ACTIONS).is_some_and(|p| {
                let settings = &*(p as *const SERVICE_FAILURE_ACTIONSW);
                settings.cActions > 0 && (*settings.lpsaActions).Type == SC_ACTION_RESTART
            })
    }
}

pub fn create(app: &Path) -> io::Result<()> {
    let manager = manager()?;
    if let Some(service) = open(&manager, NAME)? {
        return set_recovery(&service); // An update: the path never changes.
    }
    // Quoted, because the path contains spaces.
    let path = wide(&format!("\"{}\"", app.display()));
    let service = Handle::new(unsafe {
        CreateServiceW(
            manager.0,
            wide(NAME).as_ptr(),
            wide(DISPLAY_NAME).as_ptr(),
            SERVICE_ALL_ACCESS,
            SERVICE_USER_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            path.as_ptr(),
            null(),
            null_mut(),
            null(),
            null(),
            null(),
        )
    })?;
    let mut text = wide("Keeps the clipboard history and opens it on Win + V.");
    let description = SERVICE_DESCRIPTIONW { lpDescription: text.as_mut_ptr() };
    unsafe {
        let info = &description as *const _ as *const _;
        ChangeServiceConfig2W(service.0, SERVICE_CONFIG_DESCRIPTION, info);
    }
    set_recovery(&service)
}

pub fn delete_all() -> io::Result<()> {
    let manager = manager()?;
    let mut names = instances()?;
    names.push(NAME.into());
    for name in names {
        let Some(service) = open(&manager, &name)? else { continue };
        if unsafe { DeleteService(service.0) } == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(ERROR_SERVICE_MARKED_FOR_DELETE as i32) {
                return Err(e);
            }
        }
    }
    Ok(())
}
