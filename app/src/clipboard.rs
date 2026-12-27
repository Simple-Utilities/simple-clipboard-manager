//! Reading from and writing to the Windows clipboard.

use crate::history::{Content, MAX_BYTES};
use common::wide;
use std::{ptr::copy_nonoverlapping, slice, thread, time::Duration};
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};

/// Holds the clipboard open, and closes it when dropped.
struct Clipboard;

impl Clipboard {
    /// Another program may be using the clipboard, so try for about 300 ms.
    fn open(hwnd: HWND) -> Option<Self> {
        for _ in 0..20 {
            if unsafe { OpenClipboard(hwnd) } != 0 {
                return Some(Clipboard);
            }
            thread::sleep(Duration::from_millis(15));
        }
        None
    }

    fn data(&self, format: u32, limit: usize) -> Option<Vec<u8>> {
        unsafe {
            if IsClipboardFormatAvailable(format) == 0 {
                return None;
            }
            let handle = GetClipboardData(format);
            if handle.is_null() {
                return None;
            }
            let size = GlobalSize(handle);
            if size == 0 || size > limit {
                return None;
            }
            let p = GlobalLock(handle) as *const u8;
            if p.is_null() {
                return None;
            }
            let bytes = slice::from_raw_parts(p, size).to_vec();
            GlobalUnlock(handle);
            Some(bytes)
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

const HTML: &str = "HTML Format";
const RTF: &str = "Rich Text Format";
const PNG: &str = "PNG";
/// Formatting larger than this is left out; the text itself is kept.
const MAX_FORMATTING: usize = 4 * 1024 * 1024;

fn format(name: &str) -> u32 {
    unsafe { RegisterClipboardFormatW(wide(name).as_ptr()) }
}

/// The current clipboard content, unless it is empty, unsupported or marked private.
pub fn read(hwnd: HWND) -> Option<Content> {
    let clip = Clipboard::open(hwnd)?;
    let excluded = format("ExcludeClipboardContentFromMonitorProcessing");
    if unsafe { IsClipboardFormatAvailable(excluded) } != 0 {
        return None;
    }
    if let Some(v) = clip.data(format("CanIncludeInClipboardHistory"), 1024) {
        if v.iter().take(4).all(|b| *b == 0) {
            return None;
        }
    }
    // UTF-16 text can take twice the space of its UTF-8 form.
    if let Some(raw) = clip.data(CF_UNICODETEXT as u32, MAX_BYTES * 2) {
        let units: Vec<u16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .take_while(|u| *u != 0)
            .collect();
        if !units.is_empty() {
            let formatting = |name| {
                let mut data = clip.data(format(name), MAX_FORMATTING).unwrap_or_default();
                // Windows may round the size up, which leaves zeros at the end.
                data.truncate(data.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1));
                data
            };
            let text = String::from_utf16_lossy(&units);
            return Some(Content::Text { text, html: formatting(HTML), rtf: formatting(RTF) });
        }
    }
    let mut dib = clip.data(CF_DIB as u32, MAX_BYTES)?;
    let info = DibInfo::parse(&dib)?;
    dib.truncate(info.total);
    let png = clip.data(format(PNG), MAX_BYTES).unwrap_or_default();
    Some(Content::Image { width: info.width, height: info.height, dib, png })
}

/// Puts content on the clipboard, without its formatting if `plain`. Returns false if that
/// was not possible.
pub fn write(hwnd: HWND, content: &Content, plain: bool) -> bool {
    let mut formats = Vec::new();
    match content {
        Content::Text { text, html, rtf } => {
            let utf16 = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes);
            formats.push((CF_UNICODETEXT as u32, utf16.collect::<Vec<u8>>()));
            for (name, data) in [(HTML, html), (RTF, rtf)] {
                if !plain && !data.is_empty() {
                    formats.push((format(name), [data, &[0][..]].concat()));
                }
            }
        }
        Content::Image { dib, png, .. } => {
            if !png.is_empty() {
                formats.push((format(PNG), png.clone()));
            }
            formats.push((CF_DIB as u32, dib.clone()));
        }
    }
    let Some(_clip) = Clipboard::open(hwnd) else { return false };
    if unsafe { EmptyClipboard() } == 0 {
        return false;
    }
    // `all` would stop at the first failure; the other formats are still useful.
    formats.iter().fold(false, |any, (format, bytes)| put(*format, bytes) || any)
}

fn put(format: u32, bytes: &[u8]) -> bool {
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if mem.is_null() {
            return false;
        }
        let p = GlobalLock(mem) as *mut u8;
        if !p.is_null() {
            copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            GlobalUnlock(mem);
            // On success the system owns the memory.
            if !SetClipboardData(format, mem as HANDLE).is_null() {
                return true;
            }
        }
        GlobalFree(mem);
        false
    }
}

/// Layout of a packed bitmap, checked so that drawing never reads past its end.
pub struct DibInfo {
    pub width: u32,
    pub height: u32,
    /// Where the pixels start.
    pub offset: usize,
    /// Header, colour table and pixels together.
    pub total: usize,
}

impl DibInfo {
    pub fn parse(dib: &[u8]) -> Option<Self> {
        let u32_at = |i: usize| Some(u32::from_le_bytes(dib.get(i..i + 4)?.try_into().ok()?));
        let header = u32_at(0)? as usize;
        if !(40..=1024).contains(&header) {
            return None;
        }
        let width = u32_at(4)?;
        let height = (u32_at(8)? as i32).unsigned_abs();
        if width == 0 || height == 0 || width > 65535 || height > 65535 {
            return None;
        }
        let bits = (u32_at(12)? >> 16) as usize;
        let compression = u32_at(16)?;
        let used = u32_at(32)? as usize;
        let masks = match (header, compression) {
            (40, 3) => 12,
            (40, 6) => 16,
            _ => 0,
        };
        let colours = if used == 0 && bits <= 8 { 1 << bits } else { used };
        if colours > 65536 || !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32) {
            return None;
        }
        // Only uncompressed pixels (BI_RGB, BI_BITFIELDS, BI_ALPHABITFIELDS).
        if !matches!(compression, 0 | 3 | 6) {
            return None;
        }
        let pixels = (width as usize * bits).div_ceil(32) * 4 * height as usize;
        let offset = header + masks + colours * 4;
        let total = offset + pixels;
        (total <= dib.len()).then_some(DibInfo { width, height, offset, total })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dib(w: i32, h: i32, bits: u16, compression: u32, extra: usize) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend(40u32.to_le_bytes());
        d.extend(w.to_le_bytes());
        d.extend(h.to_le_bytes());
        d.extend(1u16.to_le_bytes());
        d.extend(bits.to_le_bytes());
        d.extend(compression.to_le_bytes());
        d.resize(40 + extra, 0);
        d
    }

    #[test]
    fn dib_layout() {
        let i = DibInfo::parse(&dib(3, -2, 24, 0, 24 + 9)).unwrap();
        assert_eq!((i.width, i.height, i.offset, i.total), (3, 2, 40, 64));
        let i = DibInfo::parse(&dib(2, 2, 32, 3, 12 + 16)).unwrap();
        assert_eq!((i.offset, i.total), (52, 68));
        let i = DibInfo::parse(&dib(1, 1, 8, 0, 1024 + 4)).unwrap();
        assert_eq!(i.offset, 40 + 1024);
    }

    #[test]
    fn bad_dibs_are_rejected() {
        assert!(DibInfo::parse(&[]).is_none());
        assert!(DibInfo::parse(&dib(3, 2, 24, 0, 23)).is_none());
        assert!(DibInfo::parse(&dib(0, 2, 24, 0, 24)).is_none());
        assert!(DibInfo::parse(&dib(3, i32::MIN, 24, 0, 24)).is_none());
        assert!(DibInfo::parse(&dib(3, 2, 24, 4, 24)).is_none());
    }
}
