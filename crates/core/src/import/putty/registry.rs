//! PuTTY's and KiTTY's saved sessions in this user's registry (Windows), read
//! through the registry's own Unicode functions. `reg query` was used
//! before: its output is in the console's code page (437 or 850 on most
//! machines), so a host or username with a letter outside ASCII came out
//! wrong, or as `?` (#255). Session names are ASCII either way: PuTTY
//! escapes every other byte of a name as `%XX`.

use std::os::windows::ffi::OsStrExt;

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    REG_DWORD, REG_EXPAND_SZ, REG_SZ,
};

/// The longest name of a key or value the registry has, in UTF-16 units,
/// with its terminating null.
const NAME_UNITS: usize = 16_384;

/// A value of a session.
pub(super) enum Data {
    Text(String),
    Number(u32),
}

/// An open key, closed when dropped.
pub(super) struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `RegOpenKeyExW` and is closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain(Some(0))
        .collect()
}

fn reason(code: u32) -> String {
    std::io::Error::from_raw_os_error(code as i32).to_string()
}

/// Opens `path` below `HKEY_CURRENT_USER` to read; `None` when it is not
/// there.
pub(super) fn open_user_key(path: &str) -> Result<Option<Key>, String> {
    open(HKEY_CURRENT_USER, path)
}

fn open(parent: HKEY, path: &str) -> Result<Option<Key>, String> {
    let path = wide(path);
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `path` is null-terminated and outlives the call; `key` is a
    // valid place for the handle.
    let code = unsafe { RegOpenKeyExW(parent, path.as_ptr(), 0, KEY_READ, &mut key) };
    match code {
        ERROR_SUCCESS => Ok(Some(Key(key))),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        other => Err(reason(other)),
    }
}

impl Key {
    /// The subkey `name`; `None` when it went meanwhile.
    pub(super) fn open(&self, name: &str) -> Result<Option<Key>, String> {
        open(self.0, name)
    }

    /// The names of the subkeys, at most `limit` of them (`Err` past it).
    pub(super) fn subkeys(&self, limit: usize) -> Result<Vec<String>, Option<String>> {
        let mut names = Vec::new();
        let mut buffer = vec![0u16; NAME_UNITS];
        for index in 0.. {
            let mut length = buffer.len() as u32;
            // SAFETY: `buffer` holds `length` units; the other out
            // arguments are optional and null.
            let code = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    buffer.as_mut_ptr(),
                    &mut length,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            match code {
                ERROR_SUCCESS => {}
                ERROR_NO_MORE_ITEMS => break,
                other => return Err(Some(reason(other))),
            }
            if names.len() >= limit {
                return Err(None);
            }
            names.push(text(&buffer[..length as usize]));
        }
        Ok(names)
    }

    /// The text and number values of the key, in the registry's order;
    /// values of other types, and values longer than `max_bytes`, are left
    /// out. `budget` is what may still be read, in bytes; `Err(None)` when
    /// the key holds more.
    pub(super) fn values(
        &self,
        max_bytes: usize,
        budget: &mut u64,
    ) -> Result<Vec<(String, Data)>, Option<String>> {
        let mut values = Vec::new();
        let mut name = vec![0u16; NAME_UNITS];
        let mut data = vec![0u8; 4096];
        let mut index = 0;
        loop {
            let mut name_length = name.len() as u32;
            let mut kind = 0u32;
            let mut size = data.len() as u32;
            // SAFETY: `name` holds `name_length` units and `data` `size`
            // bytes; `kind` is a valid place for the type.
            let code = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_length,
                    std::ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut size,
                )
            };
            match code {
                ERROR_SUCCESS => {}
                ERROR_NO_MORE_ITEMS => break,
                // The data is larger than the buffer: `size` says how large.
                ERROR_MORE_DATA if (size as usize) <= max_bytes && size as usize > data.len() => {
                    data.resize(size as usize, 0);
                    continue;
                }
                // Too large to be a setting of a session: left out.
                ERROR_MORE_DATA => {
                    index += 1;
                    continue;
                }
                other => return Err(Some(reason(other))),
            }
            index += 1;
            *budget = budget.checked_sub(u64::from(size)).ok_or(None)?;
            let bytes = &data[..size as usize];
            let value = match kind {
                REG_SZ | REG_EXPAND_SZ => {
                    let units: Vec<u16> = bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| u16::from_le_bytes(*pair))
                        .collect();
                    Data::Text(text(&units))
                }
                REG_DWORD if bytes.len() == 4 => {
                    Data::Number(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                }
                _ => continue,
            };
            values.push((text(&name[..name_length as usize]), value));
        }
        Ok(values)
    }
}

/// UTF-16 up to its first null, as text (an unpaired surrogate becomes
/// U+FFFD).
fn text(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}
