//! Installs or removes Simple Clipboard Manager for every user of this PC.
//!
//! `simple-clipboard-manager-setup.exe [/uninstall] [/quiet]`
#![windows_subsystem = "windows"]

mod data;
mod registry;
mod service;
mod task;
mod wizard;

use common::{APP_EXE, HELPER_EXE};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::{fs, io, process::Command, slice, thread, time::Duration};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Shutdown::*;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, FOLDERID_System, SHGetKnownFolderPath,
};

static APP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/simple-clipboard-manager.exe"));
static HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/simple-clipboard-manager-helper.exe"));
const SETUP_EXE: &str = "setup.exe";
const UNINSTALL_KEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\SimpleClipboardManager";
const POLICY_KEY: &str = r"SOFTWARE\Policies\Microsoft\Windows\System";
const POLICY: &str = "AllowClipboardHistory";
/// Holds the policy value found at first install; absent if there was none.
const OLD_POLICY: &str = "PreviousClipboardPolicy";

/// How the work ended.
pub enum Done {
    Running,
    /// Windows makes the service for a user only at sign-in.
    StartsAtSignIn,
    /// Running, but Windows takes the restart settings only at the next sign-in.
    RestartAtSignIn,
    Removed,
}

/// Called after each step, for the progress bar.
pub type Step<'a> = &'a dyn Fn();
/// Both `install` and `uninstall` have this many.
pub const STEPS: usize = 5;

fn main() {
    let has = |flag: &str| std::env::args().skip(1).any(|a| a.eq_ignore_ascii_case(flag));
    let (remove, quiet) = (has("/uninstall"), has("/quiet"));
    let work = if remove { uninstall } else { install };
    let (result, leave) =
        if quiet { (Some(work(&|| ())), false) } else { wizard::run(remove, work) };
    let ended = match result {
        Some(Ok(Done::Removed)) if is_installed_copy() => delete_self(leave),
        Some(Ok(_)) if leave => sign_out(),
        Some(Err(e)) => Err(e),
        _ => Ok(()),
    };
    if let Err(e) = ended {
        std::process::exit(e.raw_os_error().unwrap_or(1));
    }
}

/// Not forced: programs with unsaved work can still ask the user to save it.
fn sign_out() -> io::Result<()> {
    let reason = SHTDN_REASON_MAJOR_APPLICATION
        | SHTDN_REASON_MINOR_INSTALLATION
        | SHTDN_REASON_FLAG_PLANNED;
    match unsafe { ExitWindowsEx(EWX_LOGOFF, reason) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Whether this program is the copy in the installation folder.
fn is_installed_copy() -> bool {
    let installed = install_dir().map(|dir| dir.join(SETUP_EXE));
    matches!((std::env::current_exe(), installed), (Ok(me), Ok(setup)) if me == setup)
}

fn install(step: Step) -> io::Result<Done> {
    if APP.is_empty() || HELPER.is_empty() {
        return Err(io::Error::other("This setup file does not contain the programs."));
    }
    let dir = install_dir()?;
    let (app, setup) = (dir.join(APP_EXE), dir.join(SETUP_EXE));
    let helper = dir.join(HELPER_EXE);
    service::stop_instances()?;
    step();

    fs::create_dir_all(&dir)?;
    replace(&app, APP)?;
    // A running helper ends by itself a second after the app does.
    replace(&helper, HELPER)?;
    let me = std::env::current_exe()?;
    if me != setup {
        replace(&setup, &fs::read(me)?)?;
    }
    step();

    // Written first, so that an installation that fails later can still be removed.
    let first_install = !registry::exists(UNINSTALL_KEY);
    if first_install {
        data::delete_all()?; // A first installation starts empty.
    }
    let quoted = format!("\"{}\"", setup.display());
    let set = |name, value: &str| registry::set_string(UNINSTALL_KEY, name, value);
    set("DisplayName", "Simple Clipboard Manager")?;
    set("DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    set("DisplayIcon", &app.display().to_string())?;
    set("InstallLocation", &dir.display().to_string())?;
    set("UninstallString", &format!("{quoted} /uninstall"))?;
    set("QuietUninstallString", &format!("{quoted} /uninstall /quiet"))?;
    registry::set_dword(UNINSTALL_KEY, "NoModify", 1)?;
    registry::set_dword(UNINSTALL_KEY, "NoRepair", 1)?;
    if first_install {
        if let Some(old) = registry::get_dword(POLICY_KEY, POLICY) {
            registry::set_dword(UNINSTALL_KEY, OLD_POLICY, old)?;
        }
    }

    service::create(&app)?;
    step();
    task::create(&helper)?;
    registry::set_dword(POLICY_KEY, POLICY, 0)?;
    step();

    let started = service::start_instances()?;
    step();
    Ok(match started {
        service::Started { running: 0, .. } => Done::StartsAtSignIn,
        service::Started { recovery: false, .. } => Done::RestartAtSignIn,
        _ => Done::Running,
    })
}

fn uninstall(step: Step) -> io::Result<Done> {
    service::stop_instances()?;
    step();
    service::delete_all()?;
    step();
    task::delete()?;
    step();
    if registry::exists(UNINSTALL_KEY) {
        match registry::get_dword(UNINSTALL_KEY, OLD_POLICY) {
            Some(old) => registry::set_dword(POLICY_KEY, POLICY, old)?,
            None => registry::delete_value(POLICY_KEY, POLICY)?,
        }
    }
    step();
    data::delete_all()?;
    let dir = install_dir()?;
    remove_file(&dir.join(APP_EXE))?;
    remove_file(&dir.join(HELPER_EXE))?;
    if !is_installed_copy() {
        remove_file(&dir.join(SETUP_EXE))?;
        let _ = fs::remove_dir(&dir);
    }
    registry::delete_key(UNINSTALL_KEY)?;
    step();
    Ok(Done::Removed)
}

/// A running program cannot delete itself, so a hidden command does it once this program has
/// closed. It also signs out if asked to: an earlier sign-out would end the command too soon.
fn delete_self(then_sign_out: bool) -> io::Result<()> {
    let dir = install_dir()?;
    let setup = dir.join(SETUP_EXE).display().to_string();
    let system = known_folder(&FOLDERID_System)?;
    let tools = system.display();
    // Tries for about 15 seconds. The ping is only a pause of one second.
    let mut line = format!(
        "for /l %n in (1,1,15) do if exist \"{setup}\" (del \"{setup}\" 2>nul & \
         if exist \"{setup}\" \"{tools}\\ping.exe\" -n 2 127.0.0.1 >nul)"
    );
    line += &format!(" & rmdir \"{}\"", dir.display());
    if then_sign_out {
        line += &format!(" & \"{tools}\\shutdown.exe\" /l");
    }
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new(system.join("cmd.exe"))
        .raw_arg(format!("/d /s /c \"{line}\""))
        .current_dir(&system)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(())
}

/// Writes to a temporary file first, so a failure never leaves half a program behind.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("new");
    let result = fs::write(&tmp, bytes).and_then(|_| retry(|| fs::rename(&tmp, path)));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn remove_file(path: &Path) -> io::Result<()> {
    retry(|| match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    })
}

/// A program that has just stopped can keep its file locked for a moment.
fn retry(action: impl Fn() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..20 {
        if action().is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(150));
    }
    action()
}

fn install_dir() -> io::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_ProgramFiles)?.join("Simple Clipboard Manager"))
}

/// Asks Windows for the folder. Environment variables could have been changed by the user.
fn known_folder(id: *const windows_sys::core::GUID) -> io::Result<PathBuf> {
    unsafe {
        let mut p = null_mut();
        let hr = SHGetKnownFolderPath(id, 0, null_mut(), &mut p);
        if hr < 0 {
            return Err(io::Error::from_raw_os_error(hr));
        }
        let len = (0..).take_while(|i| *p.add(*i) != 0).count();
        let path = String::from_utf16_lossy(slice::from_raw_parts(p, len));
        CoTaskMemFree(p as *const _);
        Ok(path.into())
    }
}
