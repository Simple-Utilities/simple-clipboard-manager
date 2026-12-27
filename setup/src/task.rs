//! The Task Scheduler entry that starts the helper for administrator windows.

use common::HELPER_TASK;
use std::{io, path::Path};
use windows::core::{BSTR, HRESULT};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Variant::VARIANT;

/// Administrators and the system may change the entry; signed-in users may only see and
/// start it.
const ACCESS: &str = "D:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;GRGX;;;IU)";

fn error(e: windows::core::Error) -> io::Error {
    io::Error::other(format!("Task Scheduler: {e}"))
}

fn root() -> windows::core::Result<ITaskFolder> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        service.Connect(&none, &none, &none, &none)?;
        service.GetFolder(&BSTR::from("\\"))
    }
}

/// Creates the entry, or replaces and enables an existing one. It has no trigger: the app
/// starts it when an administrator window comes to the front.
pub fn create(helper: &Path) -> io::Result<()> {
    let xml = definition(&helper.display().to_string());
    let none = VARIANT::default();
    unsafe {
        root().and_then(|root| {
            root.RegisterTask(
                &BSTR::from(HELPER_TASK),
                &BSTR::from(xml),
                TASK_CREATE_OR_UPDATE.0,
                &none,
                &none,
                TASK_LOGON_SERVICE_ACCOUNT,
                &VARIANT::from(ACCESS),
            )
        })
    }
    .map(drop)
    .map_err(error)
}

pub fn delete() -> io::Result<()> {
    remove(HELPER_TASK)
}

fn remove(name: &str) -> io::Result<()> {
    let result = root().and_then(|root| unsafe { root.DeleteTask(&BSTR::from(name), 0) });
    match result {
        Err(e) if e.code() != HRESULT::from(ERROR_FILE_NOT_FOUND) => Err(error(e)),
        _ => Ok(()),
    }
}

fn definition(helper: &str) -> String {
    let helper = helper.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Lets Simple Clipboard Manager open with Win + V and paste while a program running as administrator is in front. Without this entry, only those windows are not supported. Run setup again to restore it.</Description>
  </RegistrationInfo>
  <Principals>
    <Principal id="System">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Queue</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="System">
    <Exec>
      <Command>"{helper}"</Command>
      <Arguments>--start</Arguments>
    </Exec>
  </Actions>
</Task>"#
    )
}
