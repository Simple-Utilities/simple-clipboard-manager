//! The setup wizard: a start page, a progress page and a last page. It uses the wizard
//! control that comes with Windows.

use crate::{registry, Done, Step, STEPS, UNINSTALL_KEY};
use common::wide;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use std::{io, thread};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const TITLE: &str = "Simple Clipboard Manager Setup";
const VERSION: &str = env!("CARGO_PKG_VERSION");

// Icon, page templates and controls in setup.rc.
const ICON: u16 = 1;
const PAGES: [u16; 3] = [101, 102, 103];
const ID_TEXT: i32 = 1001;
const ID_BAR: i32 = 1002;
const ID_ERROR_ICON: i32 = 1003;
const ID_ERROR_TEXT: i32 = 1004;

/// From the current commctrl.h. `windows-sys` has the value of an older version.
const PSH_WIZARD97: u32 = 0x0100_0000;
// Buttons of the wizard window itself, from prsht.h.
const ID_BACK: i32 = 0x3023;
const ID_NEXT: i32 = 0x3024;
const ID_FINISH: i32 = 0x3025;

/// To a page: set the buttons, after the wizard has finished switching pages.
const WM_BUTTONS: u32 = WM_APP + 1;
/// To the progress page: one more step is done.
const WM_STEP: u32 = WM_APP + 2;
/// To the progress page: the work has ended, and `RESULT` is set.
const WM_ENDED: u32 = WM_APP + 3;
const TIMER_LAST_PAGE: usize = 1;

type Work = fn(Step) -> io::Result<Done>;

#[derive(Clone, Copy, PartialEq)]
enum Task {
    Install,
    Update,
    Repair,
    Remove,
}

struct Job {
    task: Task,
    /// The version found on this PC; empty if there is none.
    old_version: String,
    work: Work,
}

static JOB: OnceLock<Job> = OnceLock::new();
static RESULT: Mutex<Option<io::Result<Done>>> = Mutex::new(None);
static SIGN_OUT: AtomicBool = AtomicBool::new(false);

/// Shows the wizard. Returns the result of the work, or `None` if the user cancelled, and
/// whether the user wants to sign out now.
pub fn run(remove: bool, work: Work) -> (Option<io::Result<Done>>, bool) {
    let old_version = registry::get_string(UNINSTALL_KEY, "DisplayVersion").unwrap_or_default();
    let task = match old_version.as_str() {
        _ if remove => Task::Remove,
        "" => Task::Install,
        VERSION => Task::Repair,
        _ => Task::Update,
    };
    let job = JOB.get_or_init(|| Job { task, old_version, work });

    let progress = match job.task {
        Task::Install => "Installing...",
        Task::Update => "Updating...",
        Task::Repair => "Repairing...",
        Task::Remove => "Removing...",
    };
    let title = wide(TITLE);
    let headings = [wide(start_heading(job.task)), wide(progress), wide(TITLE)];
    let procs: [DLGPROC; 3] = [Some(start_page), Some(progress_page), Some(last_page)];
    unsafe {
        InitCommonControls();
        let instance = GetModuleHandleW(null());
        let mut pages: [PROPSHEETPAGEW; 3] = zeroed();
        for (i, page) in pages.iter_mut().enumerate() {
            page.dwSize = size_of::<PROPSHEETPAGEW>() as u32;
            page.dwFlags = PSP_USETITLE | PSP_USEHEADERTITLE;
            page.hInstance = instance;
            page.Anonymous1.pszTemplate = resource(PAGES[i]);
            page.pszTitle = title.as_ptr();
            page.pszHeaderTitle = headings[i].as_ptr();
            page.pfnDlgProc = procs[i];
        }
        let picture = header_picture(instance);
        let mut sheet: PROPSHEETHEADERW_V2 = zeroed();
        sheet.dwSize = size_of::<PROPSHEETHEADERW_V2>() as u32;
        sheet.dwFlags =
            PSH_WIZARD97 | PSH_PROPSHEETPAGE | PSH_USEICONID | PSH_HEADER | PSH_USEHBMHEADER;
        sheet.hInstance = instance;
        sheet.Anonymous1.pszIcon = resource(ICON);
        sheet.pszCaption = title.as_ptr();
        sheet.nPages = pages.len() as u32;
        sheet.Anonymous3.ppsp = pages.as_mut_ptr();
        sheet.Anonymous5.hbmHeader = picture;
        let shown = PropertySheetW(&mut sheet);
        DeleteObject(picture);
        if shown == -1 {
            return (Some(Err(io::Error::last_os_error())), false);
        }
    }
    (RESULT.lock().unwrap().take(), SIGN_OUT.load(SeqCst))
}

fn start_heading(task: Task) -> &'static str {
    match task {
        Task::Install => "Install Simple Clipboard Manager",
        Task::Update => "Update Simple Clipboard Manager",
        Task::Repair => "Repair Simple Clipboard Manager",
        Task::Remove => "Remove Simple Clipboard Manager",
    }
}

unsafe extern "system" fn start_page(page: HWND, msg: u32, _: WPARAM, lp: LPARAM) -> isize {
    let job = JOB.get().unwrap();
    match msg {
        WM_INITDIALOG => {
            let text = match job.task {
                Task::Install => "Replaces the Windows clipboard history on Win + V for all \
                                  users.\n\nItems in the Windows history may be lost, \
                                  including pinned ones."
                    .into(),
                Task::Update => format!(
                    "Replaces version {} with {VERSION}.\n\nItems that are not pinned will be \
                     cleared.",
                    job.old_version
                ),
                Task::Repair => format!(
                    "Installs version {VERSION} again.\n\nItems that are not pinned will be \
                     cleared."
                ),
                Task::Remove => "Win + V goes back to Windows.\n\nAll items of all users will be deleted, \
                                 including pinned ones."
                    .into(),
            };
            SetDlgItemTextW(page, ID_TEXT, wide(&text).as_ptr());
            centre(GetParent(page));
            return 1;
        }
        WM_NOTIFY if code(lp) == PSN_SETACTIVE => activate(page, PSWIZB_NEXT),
        WM_BUTTONS => {
            let action = match job.task {
                Task::Install => "&Install",
                Task::Update => "&Update",
                Task::Repair => "&Repair",
                Task::Remove => "&Remove",
            };
            buttons(page, &[(ID_NEXT, action), (IDCANCEL, "Cancel")], ID_NEXT);
        }
        _ => return 0,
    }
    1
}

unsafe extern "system" fn progress_page(page: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    let bar = GetDlgItem(page, ID_BAR);
    match msg {
        WM_INITDIALOG => {
            SendMessageW(bar, PBM_SETRANGE32, 0, STEPS as isize);
            SendMessageW(bar, PBM_SETSTEP, 1, 0);
        }
        WM_NOTIFY if code(lp) == PSN_SETACTIVE => activate(page, 0),
        // Stopping halfway would leave part of the program behind.
        WM_NOTIFY if code(lp) == PSN_QUERYCANCEL => {
            SetWindowLongPtrW(page, DWLP_MSGRESULT as i32, 1);
        }
        WM_BUTTONS => {
            buttons(page, &[(IDCANCEL, "Cancel")], 0);
            EnableWindow(GetDlgItem(GetParent(page), IDCANCEL), 0);
            let target = page as usize;
            thread::spawn(move || {
                let post = move |msg| {
                    PostMessageW(target as HWND, msg, 0, 0);
                };
                let result = (JOB.get().unwrap().work)(&|| post(WM_STEP));
                *RESULT.lock().unwrap() = Some(result);
                post(WM_ENDED);
            });
        }
        WM_STEP => {
            SendMessageW(bar, PBM_STEPIT, 0, 0);
        }
        WM_ENDED => {
            // Leaves the full bar visible for a moment.
            SetTimer(page, TIMER_LAST_PAGE, 400, None);
        }
        WM_TIMER if wp == TIMER_LAST_PAGE => {
            KillTimer(page, TIMER_LAST_PAGE);
            PostMessageW(GetParent(page), PSM_SETCURSEL, 2, 0);
        }
        _ => return 0,
    }
    1
}

unsafe extern "system" fn last_page(page: HWND, msg: u32, _: WPARAM, lp: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            let (heading, text) = last_texts(RESULT.lock().unwrap().as_ref());
            let failed = !matches!(*RESULT.lock().unwrap(), Some(Ok(_)));
            let (show, hide) = if failed { (ID_ERROR_TEXT, ID_TEXT) } else { (ID_TEXT, ID_ERROR_TEXT) };
            ShowWindow(GetDlgItem(page, hide), SW_HIDE);
            SetDlgItemTextW(page, show, wide(&text).as_ptr());
            if failed {
                let icon = LoadIconW(null_mut(), IDI_ERROR);
                SendDlgItemMessageW(page, ID_ERROR_ICON, STM_SETICON, icon as usize, 0);
            }
            let heading = wide(heading);
            SendMessageW(GetParent(page), PSM_SETHEADERTITLEW, 2, heading.as_ptr() as isize);
        }
        WM_NOTIFY if code(lp) == PSN_SETACTIVE => activate(page, PSWIZB_FINISH),
        WM_NOTIFY if code(lp) == PSN_WIZFINISH => SIGN_OUT.store(true, SeqCst),
        WM_BUTTONS => {
            EnableWindow(GetDlgItem(GetParent(page), IDCANCEL), 1);
            // Windows calls this procedure again while the buttons change, so the lock must be
            // free by then.
            let sign_out = matches!(
                *RESULT.lock().unwrap(),
                Some(Ok(Done::StartsAtSignIn | Done::RestartAtSignIn | Done::Removed))
            );
            // The Cancel button only closes the wizard. It stays the default, so that nobody
            // signs out by accident.
            if sign_out {
                let both = [(ID_FINISH, "Sign out &now"), (IDCANCEL, "Sign out &later")];
                buttons(page, &both, IDCANCEL);
            } else {
                buttons(page, &[(IDCANCEL, "&Close")], IDCANCEL);
            }
        }
        _ => return 0,
    }
    1
}

fn last_texts(result: Option<&io::Result<Done>>) -> (&'static str, String) {
    let task = JOB.get().unwrap().task;
    let done = match task {
        Task::Install => "installed",
        Task::Update => "updated",
        Task::Repair => "repaired",
        Task::Remove => "removed",
    };
    match result {
        Some(Ok(Done::Running)) => (
            "Ready to use",
            format!("Simple Clipboard Manager is {done} and running.\n\nPress Win + V to open it."),
        ),
        Some(Ok(Done::StartsAtSignIn)) => (
            "Sign out to finish",
            format!(
                "Simple Clipboard Manager is {done} and starts at your next sign-in.\n\nSave \
                 your work before signing out."
            ),
        ),
        Some(Ok(Done::RestartAtSignIn)) => (
            "Sign out to finish",
            format!(
                "Simple Clipboard Manager is {done} and running. After you next sign in, \
                 Windows also restarts it if it crashes.\n\nSave your work before signing out."
            ),
        ),
        Some(Ok(Done::Removed)) => (
            "Sign out to finish",
            "Simple Clipboard Manager is removed. Win + V goes back to Windows at your next \
             sign-in.\n\nSave your work before signing out."
                .into(),
        ),
        Some(Err(e)) if task == Task::Remove => {
            ("Removal did not finish", format!("{}\n\nTry removing it again.", reason(e)))
        }
        Some(Err(e)) => {
            ("Installation did not finish", format!("{}\n\nRun setup again to retry.", reason(e)))
        }
        None => ("Setup did not finish", "Run setup again to retry.".into()),
    }
}

fn reason(e: &io::Error) -> String {
    match e.raw_os_error().map(|c| c as u32) {
        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION) => {
            "Another program is using or blocking a file or setting that setup must change.".into()
        }
        _ => e.to_string(),
    }
}

/// Windows takes the number of a resource in place of a pointer to its name.
fn resource(id: u16) -> *const u16 {
    id as usize as *const u16
}

unsafe fn code(lp: LPARAM) -> u32 {
    (*(lp as *const NMHDR)).code
}

/// Accepts the page and sets which buttons exist. Their look follows in `WM_BUTTONS`.
unsafe fn activate(page: HWND, which: u32) {
    SetWindowLongPtrW(page, DWLP_MSGRESULT as i32, 0);
    PostMessageW(GetParent(page), PSM_SETWIZBUTTONS, 0, which as isize);
    PostMessageW(page, WM_BUTTONS, 0, 0);
}

/// Shows only these buttons, from left to right, wide enough for their labels, and gives
/// the focus to `default`.
unsafe fn buttons(page: HWND, shown: &[(i32, &str)], default: i32) {
    let sheet = GetParent(page);
    for id in [ID_BACK, ID_NEXT, ID_FINISH] {
        if !shown.iter().any(|(s, _)| *s == id) {
            ShowWindow(GetDlgItem(sheet, id), SW_HIDE);
        }
    }
    // The Cancel button keeps its place at the right edge.
    let cancel = rect(sheet, GetDlgItem(sheet, IDCANCEL));
    let (mut right, height) = (cancel.right, cancel.bottom - cancel.top);
    let normal = {
        let next = rect(sheet, GetDlgItem(sheet, ID_NEXT));
        next.right - next.left
    };
    let font = SendMessageW(page, WM_GETFONT, 0, 0) as usize;
    for (id, label) in shown.iter().rev() {
        let button = GetDlgItem(sheet, *id);
        SendMessageW(button, WM_SETFONT, font, 0);
        SetWindowTextW(button, wide(label).as_ptr());
        let mut ideal: SIZE = zeroed();
        SendMessageW(button, BCM_GETIDEALSIZE, 0, &mut ideal as *mut _ as isize);
        let width = normal.max(ideal.cx + height / 2);
        SetWindowPos(button, null_mut(), right - width, cancel.top, width, height, SWP_NOZORDER);
        ShowWindow(button, SW_SHOW);
        right -= width + height / 3;
    }
    if default != 0 {
        SendMessageW(sheet, WM_NEXTDLGCTL, GetDlgItem(sheet, default) as usize, 1);
    }
}

unsafe fn rect(parent: HWND, child: HWND) -> RECT {
    let mut r: RECT = zeroed();
    GetWindowRect(child, &mut r);
    MapWindowPoints(null_mut(), parent, &mut r as *mut _ as *mut POINT, 2);
    r
}

unsafe fn centre(window: HWND) {
    let (mut w, mut area): (RECT, RECT) = (zeroed(), zeroed());
    GetWindowRect(window, &mut w);
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut _ as *mut _, 0);
    let x = area.left + (area.right - area.left - (w.right - w.left)) / 2;
    let y = area.top + (area.bottom - area.top - (w.bottom - w.top)) / 2;
    SetWindowPos(window, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
}

/// The program's icon on the background colour of the wizard's heading.
unsafe fn header_picture(instance: HINSTANCE) -> HBITMAP {
    let scale = |n: i32| n * GetDpiForSystem() as i32 / 96;
    let (size, icon_size) = (scale(49), scale(32));
    let screen = GetDC(null_mut());
    let dc = CreateCompatibleDC(screen);
    let bitmap = CreateCompatibleBitmap(screen, size, size);
    ReleaseDC(null_mut(), screen);
    let old = SelectObject(dc, bitmap);
    FillRect(dc, &RECT { left: 0, top: 0, right: size, bottom: size }, GetSysColorBrush(COLOR_WINDOW));
    let icon = LoadImageW(instance, resource(ICON), IMAGE_ICON, icon_size, icon_size, 0);
    let at = (size - icon_size) / 2;
    DrawIconEx(dc, at, at, icon as HICON, icon_size, icon_size, 0, null_mut(), DI_NORMAL);
    DestroyIcon(icon as HICON);
    SelectObject(dc, old);
    DeleteDC(dc);
    bitmap
}
