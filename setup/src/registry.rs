//! Small helpers for values under HKEY_LOCAL_MACHINE.

use common::wide;
use std::{ffi::c_void, io, ptr::null_mut};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::*;

fn check(code: u32) -> io::Result<()> {
    match code {
        ERROR_SUCCESS => Ok(()),
        e => Err(io::Error::from_raw_os_error(e as i32)),
    }
}

pub fn exists(key: &str) -> bool {
    unsafe {
        let mut h = null_mut();
        let found = RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), 0, KEY_READ, &mut h);
        if found == ERROR_SUCCESS {
            RegCloseKey(h);
        }
        found == ERROR_SUCCESS
    }
}

fn set(key: &str, name: &str, kind: u32, data: *const c_void, size: usize) -> io::Result<()> {
    let (key, name) = (wide(key), wide(name));
    check(unsafe {
        RegSetKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), kind, data, size as u32)
    })
}

pub fn set_string(key: &str, name: &str, value: &str) -> io::Result<()> {
    let v = wide(value);
    set(key, name, REG_SZ, v.as_ptr() as _, v.len() * 2)
}

pub fn set_dword(key: &str, name: &str, value: u32) -> io::Result<()> {
    set(key, name, REG_DWORD, &value as *const u32 as _, 4)
}

pub fn get_dword(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let (mut value, mut size) = (0u32, 4u32);
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut value as *mut u32 as _,
            &mut size,
        )
    };
    (code == ERROR_SUCCESS).then_some(value)
}

pub fn get_string(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buf = [0u16; 520];
    let mut size = size_of_val(&buf) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr() as _,
            &mut size,
        )
    };
    let text = buf.iter().take_while(|c| **c != 0).copied().collect::<Vec<_>>();
    (code == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&text))
}

pub fn delete_value(key: &str, name: &str) -> io::Result<()> {
    let (key, name) = (wide(key), wide(name));
    match unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => check(code),
    }
}

pub fn delete_key(key: &str) -> io::Result<()> {
    match unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, wide(key).as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => check(code),
    }
}

pub fn subkeys(key: &str) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    unsafe {
        let mut h = null_mut();
        check(RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), 0, KEY_READ, &mut h))?;
        let mut buf = [0u16; 256];
        for i in 0.. {
            let mut len = buf.len() as u32;
            let none = null_mut();
            let code = RegEnumKeyExW(h, i, buf.as_mut_ptr(), &mut len, none as _, none, none as _, none as _);
            if code != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        RegCloseKey(h);
    }
    Ok(names)
}
