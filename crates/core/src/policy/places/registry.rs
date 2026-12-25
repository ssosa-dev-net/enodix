//! The part of the registry Group Policy writes on Windows, one value for
//! each setting. Only an administrator can write there, and unlike a file,
//! nobody who can read it can keep it from the others.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::time::{Duration, SystemTime};

use windows_sys::Win32::Foundation::{
    ERROR_COMMITMENT_LIMIT, ERROR_FILE_NOT_FOUND, ERROR_KEY_DELETED, ERROR_MORE_DATA,
    ERROR_NOT_ENOUGH_MEMORY, ERROR_NOT_ENOUGH_QUOTA, ERROR_NO_MORE_ITEMS,
    ERROR_NO_SYSTEM_RESOURCES, ERROR_OUTOFMEMORY, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    ERROR_WORKING_SET_QUOTA, FILETIME,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumValueW, RegOpenKeyExW, RegQueryInfoKeyW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ,
};

use super::windows::{judge_key, Changers};
use super::{Data, Reading, ValuesRead, Writers, GROUP_POLICY_SUBKEY};
use crate::policy::text::MAX_FILE_BYTES;

/// The longest name of a value, in UTF-16 units, with its final zero.
const NAME_UNITS: usize = 16_384;

/// Windows applies a changed policy by deleting its values and writing them
/// again: a key written so short a time ago may not have them all yet.
const BEING_WRITTEN: Duration = Duration::from_secs(2);

/// What Group Policy says on this computer.
pub(in crate::policy) fn read() -> Reading {
    read_key(HKEY_LOCAL_MACHINE, GROUP_POLICY_SUBKEY, &Writers::default())
}

/// Reads `path` below this user's own part of the registry as if Group
/// Policy wrote there, for the tests.
#[doc(hidden)]
pub fn read_users_key_for_tests(path: &str, writers: &Writers) -> Reading {
    read_key(HKEY_CURRENT_USER, path, writers)
}

fn read_key(root: HKEY, path: &str, writers: &Writers) -> Reading {
    let key = match Key::open(root, path) {
        Ok(key) => key,
        Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => {
            // The key goes as well when Windows deletes its last value: to
            // write them again it makes a new one in the same key above.
            let above = path.rsplit_once('\\').map(|(above, _)| above);
            let being_written = above
                .and_then(|above| Key::open(root, above).ok())
                .is_some_and(|above| above.is_being_written());
            return Reading::Absent {
                folder: being_written,
            };
        }
        Err(code) => return failed(code),
    };
    let values = match key.values() {
        Ok(Some(values)) => values,
        Ok(None) => return Reading::Unreadable("it holds more than 256 KiB".into()),
        // Deleted while it was read.
        Err(ERROR_KEY_DELETED) => return Reading::Absent { folder: true },
        Err(code) => return failed(code),
    };
    let being_written = key.is_being_written();
    if values.is_empty() {
        return Reading::Absent {
            folder: being_written,
        };
    }
    let Changers {
        changeable_by,
        others,
    } = match writers.anyone {
        true => Changers::default(),
        false => judge_key(key.0, writers.user),
    };
    Reading::Values(ValuesRead {
        values,
        being_written,
        changeable_by,
        others,
    })
}

fn failed(code: u32) -> Reading {
    let reason = io::Error::from_raw_os_error(code as i32).to_string();
    match code {
        ERROR_NOT_ENOUGH_MEMORY
        | ERROR_OUTOFMEMORY
        | ERROR_NOT_ENOUGH_QUOTA
        | ERROR_NO_SYSTEM_RESOURCES
        | ERROR_WORKING_SET_QUOTA
        | ERROR_COMMITMENT_LIMIT => Reading::KeptAway {
            reason,
            exists: false,
        },
        _ => Reading::Unreadable(reason),
    }
}

/// An open key.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `RegOpenKeyExW` and is closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn open(root: HKEY, path: &str) -> Result<Self, u32> {
        let path: Vec<u16> = std::ffi::OsStr::new(path)
            .encode_wide()
            .chain([0])
            .collect();
        let mut key: HKEY = ptr::null_mut();
        // SAFETY: `path` ends with a zero and outlives the call; `key` is a
        // valid place for the handle.
        let code =
            unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut key) };
        match code {
            ERROR_SUCCESS => Ok(Self(key)),
            code => Err(code),
        }
    }

    /// Everything the key holds; `Ok(None)`: more than a policy file may.
    fn values(&self) -> Result<Option<Vec<(String, Data)>>, u32> {
        let mut values = Vec::new();
        let mut name = vec![0u16; NAME_UNITS];
        let mut data = vec![0u8; 4096];
        let mut total = 0;
        let mut index = 0;
        loop {
            let mut name_length = name.len() as u32;
            let mut size = data.len() as u32;
            let mut kind = 0;
            // SAFETY: `name` holds `name_length` units and `data` `size`
            // bytes; the other out pointers are valid.
            let code = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_length,
                    ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut size,
                )
            };
            let size = size as usize;
            match code {
                ERROR_SUCCESS => {}
                ERROR_NO_MORE_ITEMS => return Ok(Some(values)),
                ERROR_MORE_DATA if total + size > MAX_FILE_BYTES => return Ok(None),
                // Grown to what it says, or a little more: the value can
                // change until it is asked for again.
                ERROR_MORE_DATA => {
                    data.resize(size.max(data.len() + 1024), 0);
                    continue;
                }
                code => return Err(code),
            }
            index += 1;
            total += name_length as usize + size;
            if total > MAX_FILE_BYTES {
                return Ok(None);
            }
            // The key's default value has no name, so it is no setting.
            if name_length > 0 {
                let name = String::from_utf16_lossy(&name[..name_length as usize]);
                values.push((name, value(kind, &data[..size])));
            }
        }
    }

    /// Whether somebody has just written to it.
    fn is_being_written(&self) -> bool {
        let mut written = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: a valid out pointer; the others may be left out.
        let code = unsafe {
            RegQueryInfoKeyW(
                self.0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut written,
            )
        };
        // In steps of 100 nanoseconds since 1601, 11 644 473 600 seconds
        // before 1970.
        let steps = u64::from(written.dwHighDateTime) << 32 | u64::from(written.dwLowDateTime);
        let written = SystemTime::UNIX_EPOCH
            + Duration::from_nanos(
                (steps.saturating_sub(116_444_736_000_000_000)).saturating_mul(100),
            );
        let now = SystemTime::now();
        // Either way round: the clock can have been put back.
        let apart = now
            .duration_since(written)
            .unwrap_or_else(|later| later.duration());
        code == ERROR_SUCCESS && apart < BEING_WRITTEN
    }
}

/// What a value of the type `kind` holds.
fn value(kind: u32, data: &[u8]) -> Data {
    match kind {
        REG_SZ | REG_EXPAND_SZ => Data::Text(texts(data).next().unwrap_or_default()),
        REG_MULTI_SZ => Data::List(texts(data).filter(|text| !text.is_empty()).collect()),
        REG_DWORD => match data.try_into() {
            Ok(bytes) => Data::Number(u32::from_le_bytes(bytes)),
            Err(_) => Data::Other,
        },
        _ => Data::Other,
    }
}

/// The strings in `data`, each of which ends with a zero; the last one may
/// lack it.
fn texts(data: &[u8]) -> impl Iterator<Item = String> {
    let (pairs, _) = data.as_chunks::<2>();
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    let texts: Vec<String> = units
        .split(|unit| *unit == 0)
        .map(String::from_utf16_lossy)
        .collect();
    texts.into_iter()
}
