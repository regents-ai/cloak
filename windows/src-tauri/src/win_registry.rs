//! The few reads and writes of the Windows registry Cloak makes: its own startup entry
//! (plan row 125) and the PC's description (plan row 128). Each is one call, so no key is
//! ever left open.

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};

/// Which part of the registry a key is under.
#[derive(Clone, Copy)]
pub enum Hive {
    /// The signed-in user's own settings.
    CurrentUser,
    /// The PC's settings, read only.
    LocalMachine,
}

impl Hive {
    fn key(self) -> HKEY {
        match self {
            Hive::CurrentUser => HKEY_CURRENT_USER,
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        }
    }
}

/// `text` as Windows takes it: UTF-16 ending in a zero.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The text kept as `name` under `key`; `None` when it is missing, not text, or longer
/// than 1,023 characters.
pub fn read_text(hive: Hive, key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buffer = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: both names end in a zero, and `bytes` is the size of `buffer` in bytes.
    let status = unsafe {
        RegGetValueW(
            hive.key(),
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let units = (bytes as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..units]);
    // The text ends at its first zero; some values keep stray characters after it.
    text.split('\0').next().map(str::to_string)
}

/// The first byte of the binary value kept as `name` under `key`.
pub fn read_first_byte(hive: Hive, key: &str, name: &str) -> Option<u8> {
    let (key, name) = (wide(key), wide(name));
    let mut buffer = [0u8; 64];
    let mut bytes = buffer.len() as u32;
    // SAFETY: both names end in a zero, and `bytes` is the size of `buffer` in bytes.
    let status = unsafe {
        RegGetValueW(
            hive.key(),
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_BINARY,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (status == ERROR_SUCCESS && bytes > 0).then_some(buffer[0])
}

/// Keeps `value` as the text `name` under `key`. Read it back to learn whether Windows
/// took it.
pub fn write_text(hive: Hive, key: &str, name: &str, value: &str) {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    let bytes = std::mem::size_of_val(value.as_slice()) as u32;
    // SAFETY: the names and the value end in a zero, and `bytes` is the value's size in bytes.
    unsafe {
        RegSetKeyValueW(
            hive.key(),
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            bytes,
        );
    }
}

/// Removes `name` from under `key`. Read it back to learn whether Windows removed it.
pub fn delete_value(hive: Hive, key: &str, name: &str) {
    let (key, name) = (wide(key), wide(name));
    // SAFETY: both names end in a zero.
    unsafe {
        RegDeleteKeyValueW(hive.key(), key.as_ptr(), name.as_ptr());
    }
}
