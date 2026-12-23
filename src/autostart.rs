//! "Start with Windows": a value under HKCU\...\CurrentVersion\Run.

use std::ptr::null_mut;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows keeps which Run entries Task Manager or Settings turned
/// off, by the same names.
const APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const VALUE_NAME: &str = "gitstat";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_key(path: &str, access: u32) -> Option<HKEY> {
    let mut key: HKEY = null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, access, &mut key) };
    (status == ERROR_SUCCESS).then_some(key)
}

fn command_line() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.display()))
}

/// Whether `value`, an entry of `APPROVED_KEY`, turns its Run entry off: its
/// first byte is odd then. An entry with none is on.
fn turned_off(value: &[u8]) -> bool {
    value.first().is_some_and(|first| first % 2 == 1)
}

/// Whether Task Manager or Settings has turned the Run entry off.
fn is_turned_off() -> bool {
    let Some(key) = open_key(APPROVED_KEY, KEY_QUERY_VALUE) else {
        return false;
    };
    let mut buf = [0u8; 64];
    let mut len = buf.len() as u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            wide(VALUE_NAME).as_ptr(),
            null_mut(),
            null_mut(),
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    unsafe { RegCloseKey(key) };
    status == ERROR_SUCCESS && turned_off(&buf[..len as usize])
}

/// Takes back what Task Manager or Settings has turned off: with no entry
/// of its own there, the Run entry is on.
fn clear_turned_off() {
    if let Some(key) = open_key(APPROVED_KEY, KEY_SET_VALUE) {
        unsafe {
            RegDeleteValueW(key, wide(VALUE_NAME).as_ptr());
            RegCloseKey(key);
        }
    }
}

/// True when the Run entry exists, points at this executable and hasn't
/// been turned off.
pub fn is_enabled() -> bool {
    let (Some(key), Some(expected)) = (open_key(RUN_KEY, KEY_QUERY_VALUE), command_line()) else {
        return false;
    };
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            wide(VALUE_NAME).as_ptr(),
            null_mut(),
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        return false;
    }
    let value = String::from_utf16_lossy(&buf[..(len as usize / 2)]);
    value.trim_end_matches('\0').eq_ignore_ascii_case(&expected) && !is_turned_off()
}

pub fn set_enabled(enabled: bool) -> Result<(), String> {
    // Before the key is open, so a missing exe can't leave it open.
    let value = if enabled {
        Some(wide(&command_line().ok_or("can't find gitstat.exe")?))
    } else {
        None
    };
    let key = open_key(RUN_KEY, KEY_SET_VALUE).ok_or("can't open the Run registry key")?;
    let status = if let Some(value) = value {
        unsafe {
            RegSetValueExW(
                key,
                wide(VALUE_NAME).as_ptr(),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        }
    } else {
        unsafe { RegDeleteValueW(key, wide(VALUE_NAME).as_ptr()) }
    };
    unsafe { RegCloseKey(key) };
    if enabled {
        clear_turned_off();
    }
    if status == ERROR_SUCCESS || !enabled {
        Ok(())
    } else {
        Err(format!("registry error {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_odd_first_byte_turns_the_entry_off() {
        assert!(turned_off(&[3, 0, 0, 0, 0x5a, 0x11]));
        assert!(!turned_off(&[2, 0, 0, 0, 0, 0]));
        assert!(!turned_off(&[6, 0, 0, 0]));
        assert!(!turned_off(&[]));
    }
}
