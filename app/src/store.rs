//! Pinned items on disk, encrypted with DPAPI so only this Windows user can read them.

use crate::history::Content;
use std::{fs, io, path::Path, ptr::null, ptr::null_mut, slice};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

const FILE: &str = "pins.dat";
const MAGIC: &[u8] = b"CMP2";
/// Version 1.0: the same, without formatting and PNG data.
const MAGIC_V1: &[u8] = b"CMP1";

pub fn load(dir: &Path) -> Vec<Content> {
    let path = dir.join(FILE);
    let Ok(raw) = fs::read(&path) else { return Vec::new() };
    match crypt(&raw, false).ok().and_then(|d| decode(&d)) {
        Some(pins) => pins,
        None => {
            // Keep an unreadable file rather than overwrite it at the next save.
            let _ = fs::rename(&path, dir.join("pins.unreadable"));
            Vec::new()
        }
    }
}

pub fn save<'a>(dir: &Path, pins: impl Iterator<Item = &'a Content>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let tmp = dir.join("pins.tmp");
    fs::write(&tmp, crypt(&encode(pins), true)?)?;
    fs::rename(tmp, dir.join(FILE))
}

fn encode<'a>(pins: impl Iterator<Item = &'a Content>) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    for c in pins {
        let (kind, w, h, parts) = match c {
            Content::Text { text, html, rtf } => (0u32, 0, 0, [text.as_bytes(), html, rtf]),
            Content::Image { width, height, dib, png } => (1, *width, *height, [&dib[..], png, &[]]),
        };
        for n in [kind, w, h] {
            out.extend(n.to_le_bytes());
        }
        for part in parts {
            out.extend((part.len() as u32).to_le_bytes());
            out.extend(part);
        }
    }
    out
}

fn decode(data: &[u8]) -> Option<Vec<Content>> {
    let (mut rest, extras) = match data.strip_prefix(MAGIC) {
        Some(rest) => (rest, true),
        None => (data.strip_prefix(MAGIC_V1)?, false),
    };
    let mut pins = Vec::new();
    while !rest.is_empty() {
        let (kind, width, height) = (number(&mut rest)?, number(&mut rest)?, number(&mut rest)?);
        let main = part(&mut rest)?;
        let (extra1, extra2) = match extras {
            true => (part(&mut rest)?, part(&mut rest)?),
            false => Default::default(),
        };
        pins.push(match kind {
            0 => Content::Text { text: String::from_utf8(main).ok()?, html: extra1, rtf: extra2 },
            1 => Content::Image { width, height, dib: main, png: extra1 },
            _ => return None,
        });
    }
    Some(pins)
}

fn number(rest: &mut &[u8]) -> Option<u32> {
    let (n, tail) = rest.split_first_chunk::<4>()?;
    *rest = tail;
    Some(u32::from_le_bytes(*n))
}

fn part(rest: &mut &[u8]) -> Option<Vec<u8>> {
    let len = number(rest)? as usize;
    let (body, tail) = rest.split_at_checked(len)?;
    *rest = tail;
    Some(body.to_vec())
}

fn crypt(data: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    let len = u32::try_from(data.len()).map_err(io::Error::other)?;
    let input = CRYPT_INTEGER_BLOB { cbData: len, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    unsafe {
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        let ok = if protect {
            CryptProtectData(&input, null(), null(), null_mut(), null(), flags, &mut out)
        } else {
            CryptUnprotectData(&input, null_mut(), null(), null_mut(), null(), flags, &mut out)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str, html: &[u8]) -> Content {
        Content::Text { text: s.into(), html: html.into(), rtf: Vec::new() }
    }

    #[test]
    fn version_1_pins_still_load() {
        let mut old = b"CMP1".to_vec();
        for n in [0u32, 0, 0, 2] {
            old.extend(n.to_le_bytes());
        }
        old.extend(b"hi");
        for n in [1u32, 5, 6, 3] {
            old.extend(n.to_le_bytes());
        }
        old.extend([7, 8, 9]);
        let image = Content::Image { width: 5, height: 6, dib: vec![7, 8, 9], png: Vec::new() };
        assert_eq!(decode(&old), Some(vec![text("hi", b""), image]));
    }

    #[test]
    fn pins_reload_and_are_encrypted() {
        let dir = std::env::temp_dir().join(format!("cm-test-{}", std::process::id()));
        let pins = vec![
            text("secret नमस्ते 😀", b"<b>secret</b>"),
            Content::Image { width: 2, height: 1, dib: vec![1, 2, 3], png: vec![4] },
        ];
        save(&dir, pins.iter()).unwrap();
        let raw = fs::read(dir.join(FILE)).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"secret"));
        assert_eq!(load(&dir), pins);

        fs::write(dir.join(FILE), b"garbage").unwrap();
        assert!(load(&dir).is_empty());
        assert!(dir.join("pins.unreadable").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn truncated_data_is_rejected() {
        let good = encode([text("abc", b"")].iter());
        assert!(decode(&good).is_some());
        assert!(decode(&good[..good.len() - 1]).is_none());
        assert!(decode(b"nope").is_none());
    }
}
