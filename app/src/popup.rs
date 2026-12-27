//! The history window: search box, list and buttons, all standard Windows controls.

use crate::clipboard::{self, DibInfo};
use crate::history::{Content, History};
use crate::{helper, store};
use common::hook::{self, Handler, PRIVATE_KEYS};
use common::{keys, target::is_elevated, wide};
use common::{APP_WINDOW, KEY_PROPERTY, WM_HELPER_PASTE};
use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, AtomicU16, Ordering::SeqCst};
use std::{thread, time::Duration};
use std::{collections::HashMap, ffi::c_void, io, mem::size_of, mem::zeroed, path::PathBuf};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::AddClipboardFormatListener;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows_sys::Win32::System::SystemServices::SS_CENTERIMAGE;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const ID_SEARCH: i32 = 10;
const ID_LIST: i32 = 11;
const ID_PASTE: i32 = 20;
const ID_PIN: i32 = 21;
const ID_DELETE: i32 = 22;
const ID_CLEAR: i32 = 23;
/// Not a button: Shift + Enter.
const ID_PASTE_PLAIN: i32 = 24;
const WM_QUIT_REQUEST: u32 = WM_APP + 1;
const TIMER_READ: usize = 1;
/// Wait this long after a change before reading. Some programs open the clipboard a second
/// time to finish a copy, and that fails if the app has it open.
const READ_DELAY_MS: u32 = 100;

#[derive(Clone, Copy)]
struct Ui {
    window: HWND,
    label: HWND,
    search: HWND,
    list: HWND,
    buttons: [HWND; 4],
}

struct State {
    history: History,
    dir: PathBuf,
    /// Where to paste: the window that was in front when Win + V was pressed.
    target: HWND,
    font: HFONT,
    dpi: i32,
    thumbs: HashMap<u64, HBITMAP>,
}

impl State {
    fn px(&self, n: i32) -> i32 {
        n * self.dpi / 96
    }

    fn drop_thumbs(&mut self, keep: impl Fn(&History, u64) -> bool) {
        let history = &self.history;
        self.thumbs.retain(|id, bmp| {
            let keep = keep(history, *id);
            if !keep {
                unsafe { DeleteObject(*bmp as _) };
            }
            keep
        });
    }
}

// Window messages can arrive while another is being handled, so `STATE` must never be
// borrowed across a call that sends messages.
thread_local! {
    static UI: Cell<Option<Ui>> = const { Cell::new(None) };
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}
static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static PRIVATE_KEY: AtomicU16 = AtomicU16::new(0);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(|s| f(s.as_mut().expect("state is set before the window is used")))
}

/// Asks the window to close. Safe to call from any thread.
pub fn request_quit() {
    let window = WINDOW.load(SeqCst);
    if !window.is_null() {
        unsafe { PostMessageW(window, WM_QUIT_REQUEST, 0, 0) };
    }
}

pub fn run(dir: PathBuf, as_service: bool) -> io::Result<()> {
    let history = History::with_pins(store::load(&dir));
    STATE.set(Some(State {
        history,
        dir,
        target: null_mut(),
        font: null_mut(),
        dpi: 96,
        thumbs: HashMap::new(),
    }));
    let ui = create()?;
    UI.set(Some(ui));
    WINDOW.store(ui.window, SeqCst);
    unsafe {
        if AddClipboardFormatListener(ui.window) == 0 {
            return Err(io::Error::last_os_error());
        }
        register_hotkey(ui.window)?;
        hook::start(Handler { wants: |_| true, private_key: || PRIVATE_KEY.load(SeqCst) })?;
        // For renewing the hook after unlock. Not essential, so a failure is ignored.
        WTSRegisterSessionNotification(ui.window, NOTIFY_FOR_THIS_SESSION);
        if as_service {
            thread::spawn(end_if_frozen);
            thread::spawn(helper::keep_available);
        }
        let mut msg: MSG = zeroed();
        loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                0 => return Ok(()),
                -1 => return Err(io::Error::last_os_error()),
                _ => {}
            }
            if !shortcut(&ui, &msg) && IsDialogMessageW(ui.window, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// Registers the key that the hook sends in place of V, and publishes it for the helper.
fn register_hotkey(window: HWND) -> io::Result<()> {
    unsafe {
        let free = |k: &u16| RegisterHotKey(window, 1, MOD_WIN | MOD_NOREPEAT, *k as u32) != 0;
        let Some(key) = PRIVATE_KEYS.into_iter().find(free) else {
            return Err(io::Error::last_os_error());
        };
        PRIVATE_KEY.store(key, SeqCst);
        SetPropW(window, wide(KEY_PROPERTY).as_ptr(), key as usize as _);
    }
    Ok(())
}

/// Ends the process if the window stops answering, so that Windows restarts the service.
fn end_if_frozen() {
    let mut missed = 0;
    loop {
        thread::sleep(Duration::from_secs(10));
        let window = WINDOW.load(SeqCst);
        let mut answer = 0;
        let ok = unsafe {
            SendMessageTimeoutW(window, WM_NULL, 0, 0, SMTO_NORMAL, 10_000, &mut answer)
        };
        missed = if ok == 0 { missed + 1 } else { 0 };
        if missed == 2 {
            std::process::exit(ERROR_TIMEOUT as i32);
        }
    }
}

fn create() -> io::Result<Ui> {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide(APP_WINDOW);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: LoadIconW(instance, 1 as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_3DFACE + 1) as _,
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_CONTROLPARENT,
            class.as_ptr(),
            wide("Clipboard").as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
            0, 0, 100, 100,
            null_mut(), null_mut(), instance, null(),
        );
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        let child = |class: &str, text: &str, ex: u32, style: u32, id: i32| {
            CreateWindowExW(
                ex,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                0, 0, 0, 0,
                window, id as usize as _, instance, null(),
            )
        };
        let button = |text, id| child("BUTTON", text, 0, WS_TABSTOP | BS_PUSHBUTTON as u32, id);
        let list_style = LBS_NOTIFY | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT;
        let ui = Ui {
            window,
            label: child("STATIC", "&Search:", 0, SS_CENTERIMAGE, 0),
            search: child("EDIT", "", WS_EX_CLIENTEDGE, WS_TABSTOP | ES_AUTOHSCROLL as u32, ID_SEARCH),
            list: child("LISTBOX", "", WS_EX_CLIENTEDGE, WS_TABSTOP | WS_VSCROLL | list_style as u32, ID_LIST),
            buttons: [
                button("Paste", ID_PASTE),
                button("&Pin", ID_PIN),
                button("&Delete", ID_DELETE),
                button("&Clear all", ID_CLEAR),
            ],
        };
        if [ui.label, ui.search, ui.list].iter().chain(&ui.buttons).any(|h| h.is_null()) {
            return Err(io::Error::last_os_error());
        }
        Ok(ui)
    }
}

/// Sets the font and places the controls for the window's current DPI.
/// Returns the size the whole window should have.
fn layout(ui: &Ui) -> (i32, i32) {
    unsafe {
        let dpi = GetDpiForWindow(ui.window);
        let mut metrics: NONCLIENTMETRICSW = zeroed();
        metrics.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
        let p = &mut metrics as *mut _ as *mut c_void;
        SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, metrics.cbSize, p, 0, dpi);
        let font = CreateFontIndirectW(&metrics.lfMessageFont);
        let old = with(|s| {
            s.dpi = dpi as i32;
            s.drop_thumbs(|_, _| false);
            std::mem::replace(&mut s.font, font)
        });

        let px = |n: i32| n * dpi as i32 / 96;
        let (width, height, gap, row) = (px(360), px(440), px(8), px(24));
        let place = |h: HWND, x, y, w, hgt| {
            SendMessageW(h, WM_SETFONT, font as usize, 1);
            SetWindowPos(h, null_mut(), x, y, w, hgt, SWP_NOZORDER | SWP_NOACTIVATE);
        };
        let label = px(48);
        place(ui.label, gap, gap, label, row);
        place(ui.search, gap + label, gap, width - 2 * gap - label, row);
        let (top, buttons) = (2 * gap + row, height - gap - row);
        place(ui.list, gap, top, width - 2 * gap, buttons - gap - top);
        let small = px(6);
        let w = (width - 2 * gap - 3 * small) / 4;
        for (i, b) in ui.buttons.iter().enumerate() {
            place(*b, gap + i as i32 * (w + small), buttons, w, row);
        }
        SendMessageW(ui.list, LB_SETITEMHEIGHT, 0, px(46) as isize);
        if !old.is_null() {
            DeleteObject(old as _);
        }

        let mut r = RECT { left: 0, top: 0, right: width, bottom: height };
        let style = GetWindowLongPtrW(ui.window, GWL_STYLE) as u32;
        let ex = GetWindowLongPtrW(ui.window, GWL_EXSTYLE) as u32;
        AdjustWindowRectExForDpi(&mut r, style, 0, ex, dpi);
        (r.right - r.left, r.bottom - r.top)
    }
}

fn toggle(ui: &Ui) {
    unsafe {
        if IsWindowVisible(ui.window) != 0 {
            close(ui);
            return;
        }
        let target = GetForegroundWindow();
        with(|s| s.target = target);

        // Move to the right monitor first, so that the layout uses its DPI.
        let monitor = MonitorFromWindow(target, MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(monitor, &mut info);
        let area = info.rcWork;
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        SetWindowPos(ui.window, null_mut(), area.left, area.top, 0, 0, flags | SWP_NOSIZE);
        let (w, h) = layout(ui);
        let margin = with(|s| s.px(12));
        let (x, y) = (area.right - w - margin, area.bottom - h - margin);
        SetWindowPos(ui.window, null_mut(), x.max(area.left), y.max(area.top), w, h, flags);

        SetWindowTextW(ui.search, wide("").as_ptr());
        refresh(ui, Select::First);
        ShowWindow(ui.window, SW_SHOW);
        SetForegroundWindow(ui.window);
        SetFocus(ui.search);
    }
}

/// Hides the window and goes back to where the user was.
fn close(ui: &Ui) {
    let target = with(|s| s.target);
    unsafe {
        if GetForegroundWindow() == ui.window && !target.is_null() {
            SetForegroundWindow(target);
        }
        ShowWindow(ui.window, SW_HIDE);
    }
}

enum Select {
    First,
    /// The same item if it is still listed, otherwise the same position.
    Keep,
}

fn refresh(ui: &Ui, select: Select) {
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(ui.search) as usize + 1];
        let len = GetWindowTextW(ui.search, buf.as_mut_ptr(), buf.len() as i32);
        let query = String::from_utf16_lossy(&buf[..len as usize]);
        let (old_id, old_index) = (selected(ui), SendMessageW(ui.list, LB_GETCURSEL, 0, 0));
        let old_top = SendMessageW(ui.list, LB_GETTOPINDEX, 0, 0);

        // Id 0 marks the line shown when there is nothing to list.
        let mut rows = with(|s| {
            s.drop_thumbs(|h, id| h.get(id).is_some());
            let found = s.history.search(&query);
            found.iter().map(|i| (i.id, i.content.preview().replace('\n', " "))).collect::<Vec<_>>()
        });
        if rows.is_empty() {
            let text = if query.trim().is_empty() { "Nothing copied yet" } else { "No matches" };
            rows.push((0, text.into()));
        }

        SendMessageW(ui.list, WM_SETREDRAW, 0, 0);
        SendMessageW(ui.list, LB_RESETCONTENT, 0, 0);
        for (id, text) in &rows {
            let i = SendMessageW(ui.list, LB_ADDSTRING, 0, wide(text).as_ptr() as isize);
            SendMessageW(ui.list, LB_SETITEMDATA, i as usize, *id as isize);
        }
        let mut index = 0;
        if let Select::Keep = select {
            let same = rows.iter().position(|r| Some(r.0) == old_id);
            index = same.unwrap_or((old_index.max(0) as usize).min(rows.len() - 1));
            SendMessageW(ui.list, LB_SETTOPINDEX, old_top as usize, 0);
        }
        SendMessageW(ui.list, LB_SETCURSEL, index, 0);
        SendMessageW(ui.list, WM_SETREDRAW, 1, 0);
        InvalidateRect(ui.list, null(), 1);
    }
    update_buttons(ui);
}

fn selected(ui: &Ui) -> Option<u64> {
    unsafe {
        let i = SendMessageW(ui.list, LB_GETCURSEL, 0, 0);
        if i < 0 {
            return None;
        }
        let id = SendMessageW(ui.list, LB_GETITEMDATA, i as usize, 0);
        (id > 0).then_some(id as u64)
    }
}

fn update_buttons(ui: &Ui) {
    let id = selected(ui);
    let pinned = with(|s| id.and_then(|id| s.history.get(id)).is_some_and(|i| i.pinned));
    unsafe {
        SetWindowTextW(ui.buttons[1], wide(if pinned { "Un&pin" } else { "&Pin" }).as_ptr());
        for b in &ui.buttons[..3] {
            EnableWindow(*b, id.is_some() as i32);
        }
    }
}

fn command(ui: &Ui, id: i32) {
    if id == ID_CLEAR {
        with(|s| s.history.clear_unpinned());
        after_change(ui, false);
        return;
    }
    let Some(item) = selected(ui) else { return };
    match id {
        ID_PASTE | ID_PASTE_PLAIN => {
            let content = with(|s| s.history.get(item).map(|i| i.content.clone()));
            let written = content.is_some_and(|c| {
                clipboard::write(ui.window, &c, id == ID_PASTE_PLAIN)
            });
            let target = with(|s| s.target);
            // Asked now, while the target is certain to exist.
            let elevated = is_elevated(target);
            close(ui);
            if !written {
                return;
            }
            if elevated {
                // Windows blocks our keys there; the helper sends them.
                let helper = helper::window();
                unsafe { PostMessageW(helper, WM_HELPER_PASTE, target as usize, 0) };
            } else {
                keys::paste_into(target);
            }
        }
        ID_PIN => {
            with(|s| s.history.toggle_pin(item));
            after_change(ui, true);
        }
        ID_DELETE => {
            let pinned = with(|s| {
                let pinned = s.history.get(item).is_some_and(|i| i.pinned);
                s.history.remove(item);
                pinned
            });
            after_change(ui, pinned);
        }
        _ => {}
    }
}

fn after_change(ui: &Ui, pins_changed: bool) {
    unsafe { SetFocus(ui.search) };
    refresh(ui, Select::Keep);
    if pins_changed {
        save_pins();
    }
}

fn save_pins() {
    if let Err(e) = with(|s| store::save(&s.dir, s.history.pins())) {
        let text = wide(&format!("The pinned items could not be saved.\n\n{e}"));
        let flags = MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST;
        unsafe { MessageBoxW(null_mut(), text.as_ptr(), wide("Clipboard").as_ptr(), flags) };
    }
}

/// Handles the window's keyboard shortcuts. Returns true if the key was used.
fn shortcut(ui: &Ui, msg: &MSG) -> bool {
    unsafe {
        if IsChild(ui.window, msg.hwnd) == 0 && msg.hwnd != ui.window {
            return false;
        }
        let in_search = msg.hwnd == ui.search;
        let in_list = msg.hwnd == ui.list;
        // Typing while the list has focus continues the search.
        if msg.message == WM_CHAR && in_list && msg.wParam >= 0x20 {
            SetFocus(ui.search);
            let end = GetWindowTextLengthW(ui.search);
            SendMessageW(ui.search, EM_SETSEL, end as usize, end as isize);
            SendMessageW(ui.search, WM_CHAR, msg.wParam, msg.lParam);
            return true;
        }
        if msg.message != WM_KEYDOWN {
            return false;
        }
        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
        match msg.wParam as VIRTUAL_KEY {
            VK_ESCAPE => close(ui),
            VK_RETURN if in_search || in_list => {
                let shift = GetKeyState(VK_SHIFT as i32) < 0;
                command(ui, if shift { ID_PASTE_PLAIN } else { ID_PASTE });
            }
            VK_P if ctrl => command(ui, ID_PIN),
            VK_DELETE if in_list => command(ui, ID_DELETE),
            VK_DELETE if in_search && !ctrl => {
                let (mut start, mut end) = (0u32, 0u32);
                let (a, b) = (&mut start as *mut u32, &mut end as *mut u32);
                SendMessageW(ui.search, EM_GETSEL, a as usize, b as isize);
                if start != end || (end as i32) < GetWindowTextLengthW(ui.search) {
                    return false;
                }
                command(ui, ID_DELETE);
            }
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT if in_search => {
                SendMessageW(ui.list, WM_KEYDOWN, msg.wParam, msg.lParam);
            }
            _ => return false,
        }
        true
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Messages sent while the window is still being created.
    let Some(ui) = UI.get() else { return DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_HOTKEY => toggle(&ui),
        WM_CLIPBOARDUPDATE => {
            SetTimer(hwnd, TIMER_READ, READ_DELAY_MS, None);
        }
        WM_TIMER if wp == TIMER_READ => {
            KillTimer(hwnd, TIMER_READ);
            if let Some(content) = clipboard::read(hwnd) {
                if with(|s| s.history.add(content)) {
                    save_pins();
                }
                if IsWindowVisible(hwnd) != 0 {
                    refresh(&ui, Select::Keep);
                }
            }
        }
        WM_COMMAND => {
            let (id, code) = ((wp & 0xffff) as i32, (wp >> 16) as u32);
            match (id, code) {
                (ID_SEARCH, EN_CHANGE) => refresh(&ui, Select::First),
                (ID_LIST, LBN_SELCHANGE) => update_buttons(&ui),
                (ID_LIST, LBN_DBLCLK) => command(&ui, ID_PASTE),
                (ID_PASTE..=ID_CLEAR, BN_CLICKED) => command(&ui, id),
                _ => {}
            }
        }
        WM_DRAWITEM => {
            draw_item(&*(lp as *const DRAWITEMSTRUCT));
            return 1;
        }
        WM_ACTIVATE if (wp & 0xffff) as u32 == WA_INACTIVE => {
            ShowWindow(hwnd, SW_HIDE);
        }
        WM_DPICHANGED => {
            let (w, h) = layout(&ui);
            let r = &*(lp as *const RECT);
            SetWindowPos(hwnd, null_mut(), r.left, r.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WM_WTSSESSION_CHANGE if wp as u32 == WTS_SESSION_UNLOCK => hook::renew(),
        WM_POWERBROADCAST if wp as u32 == PBT_APMRESUMEAUTOMATIC => {
            hook::renew();
            return 1;
        }
        WM_CLOSE => close(&ui),
        WM_QUIT_REQUEST => {
            DestroyWindow(hwnd);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

/// Draws one row. Uses system colours only, so high contrast themes work.
unsafe fn draw_item(d: &DRAWITEMSTRUCT) {
    if d.CtlID != ID_LIST as u32 || d.itemID == u32::MAX {
        return;
    }
    let is_selected = d.itemState & ODS_SELECTED != 0 && d.itemData != 0;
    let (back, fore) = match (is_selected, d.itemData) {
        (true, _) => (COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT),
        (_, 0) => (COLOR_WINDOW, COLOR_GRAYTEXT),
        _ => (COLOR_WINDOW, COLOR_WINDOWTEXT),
    };
    FillRect(d.hDC, &d.rcItem, GetSysColorBrush(back));
    SetBkMode(d.hDC, TRANSPARENT as _);
    SetTextColor(d.hDC, GetSysColor(fore));
    let text = |s: &str, r: RECT, flags: DRAW_TEXT_FORMAT| {
        let (w, mut r) = (wide(s), r);
        DrawTextW(d.hDC, w.as_ptr(), -1, &mut r, flags | DT_NOPREFIX);
    };
    with(|s| {
        let (gutter, pad) = (s.px(18), s.px(5));
        let mut r = d.rcItem;
        let Some(item) = s.history.get(d.itemData as u64) else {
            let message = if s.history.search("").is_empty() { "Nothing copied yet" } else { "No matches" };
            text(message, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            return;
        };
        if item.pinned {
            let mark = RECT { right: r.left + gutter, ..r };
            text("\u{2605}", mark, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        r.left += gutter;
        r.right -= pad;
        let preview = item.content.preview();
        if let Content::Image { dib, .. } = &item.content {
            let (w, h) = (s.px(72), r.bottom - r.top - 2 * pad);
            let bmp = *s.thumbs.entry(item.id).or_insert_with(|| thumbnail(d.hDC, dib, w, h));
            draw_bitmap(d.hDC, bmp, r.left, r.top + pad, w, h);
            r.left += w + pad * 2;
            text(&preview, r, DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            return;
        }
        if !preview.contains('\n') {
            // Centre a preview that fits on one line.
            let mut size: SIZE = zeroed();
            let w: Vec<u16> = preview.encode_utf16().collect();
            GetTextExtentPoint32W(d.hDC, w.as_ptr(), w.len() as i32, &mut size);
            if size.cx <= r.right - r.left {
                text(&preview, r, DT_VCENTER | DT_SINGLELINE);
                return;
            }
        }
        let mut tm: TEXTMETRICW = zeroed();
        GetTextMetricsW(d.hDC, &mut tm);
        r.top += (r.bottom - r.top - 2 * tm.tmHeight) / 2;
        r.bottom = r.top + 2 * tm.tmHeight;
        text(&preview, r, DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS);
    });
    // A thin line between rows.
    let line = RECT { top: d.rcItem.bottom - 1, ..d.rcItem };
    FillRect(d.hDC, &line, GetSysColorBrush(COLOR_3DFACE));
    if d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0 {
        DrawFocusRect(d.hDC, &d.rcItem);
    }
}

/// A bitmap that fits in `w` x `h`, keeping the image's shape. Null if it cannot be made.
unsafe fn thumbnail(dc: HDC, dib: &[u8], w: i32, h: i32) -> HBITMAP {
    let Some(info) = DibInfo::parse(dib) else { return null_mut() };
    let (iw, ih) = (info.width as i32, info.height as i32);
    let scale = (w as f64 / iw as f64).min(h as f64 / ih as f64).min(1.0);
    let fit = |n: i32| ((n as f64 * scale) as i32).max(1);
    let (tw, th) = (fit(iw), fit(ih));
    let mem = CreateCompatibleDC(dc);
    let bmp = CreateCompatibleBitmap(dc, tw, th);
    let old = SelectObject(mem, bmp as _);
    SetStretchBltMode(mem, HALFTONE);
    let pixels = dib[info.offset..].as_ptr() as *const c_void;
    let header = dib.as_ptr() as *const BITMAPINFO;
    StretchDIBits(mem, 0, 0, tw, th, 0, 0, iw, ih, pixels, header, DIB_RGB_COLORS, SRCCOPY);
    SelectObject(mem, old);
    DeleteDC(mem);
    bmp
}

/// Draws the bitmap centred in the given area.
unsafe fn draw_bitmap(dc: HDC, bmp: HBITMAP, x: i32, y: i32, w: i32, h: i32) {
    let mut b: BITMAP = zeroed();
    if GetObjectW(bmp as _, size_of::<BITMAP>() as i32, &mut b as *mut _ as _) == 0 {
        return;
    }
    let mem = CreateCompatibleDC(dc);
    let old = SelectObject(mem, bmp as _);
    let (x, y) = (x + (w - b.bmWidth) / 2, y + (h - b.bmHeight) / 2);
    BitBlt(dc, x, y, b.bmWidth, b.bmHeight, mem, 0, 0, SRCCOPY);
    SelectObject(mem, old);
    DeleteDC(mem);
}
