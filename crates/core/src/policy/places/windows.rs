//! The policy file on Windows: `enodix policy\policy.yaml` below Program
//! Files, where users can read and not write. (In `ProgramData` any user
//! could make the folder before the administrator does.)
//!
//! On a computer several people use, one of them could otherwise hold the
//! file up for the rest, with nothing but the right to read it: a byte
//! range lock fails an ordinary read, and an oplock that is never answered
//! makes even the opening hang. So the file is opened with `NtCreateFile`
//! and `FILE_COMPLETE_IF_OPLOCKED`, sharing everything, and read through a
//! mapping, which no lock applies to. Its size and rights are asked of the
//! same handle, so it cannot be swapped in between.
//!
//! It is named by the computer's own drive letters (`\GLOBAL??\C:\`): a
//! user can give `C:` another meaning for their own logon session, which
//! is what `\??\C:\` and every ordinary call look at first.

use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    NtCreateFile, FILE_COMPLETE_IF_OPLOCKED, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE,
    FILE_OPEN, FILE_SYNCHRONOUS_IO_NONALERT, NTCREATEFILE_CREATE_OPTIONS,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, LocalFree, RtlNtStatusToDosError, ERROR_COMMITMENT_LIMIT, ERROR_NOT_ENOUGH_MEMORY,
    ERROR_NOT_ENOUGH_QUOTA, ERROR_NO_SYSTEM_RESOURCES, ERROR_OUTOFMEMORY, ERROR_WORKING_SET_QUOTA,
    HANDLE, NTSTATUS, OBJ_CASE_INSENSITIVE, STATUS_COMMITMENT_LIMIT, STATUS_DELETE_PENDING,
    STATUS_FILE_IS_A_DIRECTORY, STATUS_FILE_LOCK_CONFLICT, STATUS_INSUFFICIENT_RESOURCES,
    STATUS_INSUFF_SERVER_RESOURCES, STATUS_NOT_A_DIRECTORY, STATUS_NO_MEMORY, STATUS_NO_SUCH_FILE,
    STATUS_OBJECT_NAME_NOT_FOUND, STATUS_OBJECT_PATH_NOT_FOUND, STATUS_PAGEFILE_QUOTA,
    STATUS_QUOTA_EXCEEDED, STATUS_SHARING_VIOLATION, STATUS_TOO_MANY_OPENED_FILES,
    STATUS_WORKING_SET_QUOTA, UNICODE_STRING,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT,
    SE_OBJECT_TYPE, SE_REGISTRY_KEY,
};
use windows_sys::Win32::Security::{
    AccessCheck, CheckTokenMembership, CreateWellKnownSid, DuplicateTokenEx, GetAce,
    GetTokenInformation, LookupAccountSidW, MapGenericMask, SecurityIdentification,
    TokenElevationType, TokenElevationTypeDefault, TokenElevationTypeFull, TokenImpersonation,
    TokenLinkedToken, TokenUser, WinBuiltinAdministratorsSid, ACCESS_ALLOWED_ACE, ACL,
    DACL_SECURITY_INFORMATION, GENERIC_MAPPING, GROUP_SECURITY_INFORMATION, INHERIT_ONLY_ACE,
    OWNER_SECURITY_INFORMATION, PRIVILEGE_SET, PSECURITY_DESCRIPTOR, PSID, SECURITY_MAX_SID_SIZE,
    SID_NAME_USE, TOKEN_DUPLICATE, TOKEN_ELEVATION_TYPE, TOKEN_INFORMATION_CLASS,
    TOKEN_LINKED_TOKEN, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileSizeEx, GetFinalPathNameByHandleW, DELETE, FILE_ADD_FILE, FILE_ALL_ACCESS,
    FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_NAME_OPENED, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, READ_CONTROL, SYNCHRONIZE,
    VOLUME_NAME_NT, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, PAGE_READONLY,
};
use windows_sys::Win32::System::Registry::{
    HKEY, KEY_ALL_ACCESS, KEY_EXECUTE, KEY_READ, KEY_SET_VALUE, KEY_WRITE,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_ALLOWED_CALLBACK_ACE_TYPE, ACCESS_DENIED_ACE_TYPE,
    MAXIMUM_ALLOWED,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath};

use super::{add, Account, AskUser, FileRead, Reading, Writers, FILE_NAME};
use crate::policy::text::MAX_FILE_BYTES;

/// The folder below Program Files. One of its own: an organisation that
/// installs the program itself there and loosens that folder's rights for
/// updates must not loosen the policy's.
const FOLDER: &str = "enodix policy";

pub(super) const USUAL_FILE: &str = r"C:\Program Files\enodix policy\policy.yaml";

pub(super) const WHO_MAY_WRITE: &str =
    "Only administrators may have the right to change it and its folder.";

/// The rights that let somebody put other text in a file.
const CHANGES_FILE: u32 =
    FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_ATTRIBUTES | DELETE | WRITE_DAC | WRITE_OWNER;

/// The rights over a folder that let somebody put another file in the place
/// of one in it.
const CHANGES_FOLDER: u32 =
    FILE_ADD_FILE | FILE_DELETE_CHILD | FILE_WRITE_ATTRIBUTES | DELETE | WRITE_DAC | WRITE_OWNER;

/// The rights over a registry key that let somebody change what it holds.
const CHANGES_KEY: u32 = KEY_SET_VALUE | DELETE | WRITE_DAC | WRITE_OWNER;

/// Something whose rights are looked at: a file or folder, or a key.
struct Kind {
    object: SE_OBJECT_TYPE,
    rights: GENERIC_MAPPING,
}

const FILES: Kind = Kind {
    object: SE_FILE_OBJECT,
    rights: GENERIC_MAPPING {
        GenericRead: FILE_GENERIC_READ,
        GenericWrite: FILE_GENERIC_WRITE,
        GenericExecute: FILE_GENERIC_EXECUTE,
        GenericAll: FILE_ALL_ACCESS,
    },
};

const KEYS: Kind = Kind {
    object: SE_REGISTRY_KEY,
    rights: GENERIC_MAPPING {
        GenericRead: KEY_READ,
        GenericWrite: KEY_WRITE,
        GenericExecute: KEY_EXECUTE,
        GenericAll: KEY_ALL_ACCESS,
    },
};

/// Those who can change what was read.
#[derive(Default)]
pub(super) struct Changers {
    /// ... and should not.
    pub(super) changeable_by: Vec<Account>,
    /// ... which is normal.
    pub(super) others: Vec<Account>,
}

/// Asked of Windows, which reads it from a part of the registry only an
/// administrator can write; `%ProgramFiles%` is the user's.
pub(super) fn computers_file() -> Result<PathBuf, String> {
    let mut path = ptr::null_mut();
    // SAFETY: valid pointers; the string is freed below, as it must be even
    // after a failure.
    let folder = unsafe {
        let result = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, ptr::null_mut(), &mut path);
        let folder = (result >= 0 && !path.is_null()).then(|| wide_text(path));
        CoTaskMemFree(path.cast());
        folder.ok_or(result)
    };
    match folder {
        Ok(folder) => Ok(PathBuf::from(folder).join(FOLDER).join(FILE_NAME)),
        Err(code) => Err(format!(
            "Windows does not say where Program Files is ({})",
            io::Error::from_raw_os_error(code)
        )),
    }
}

pub(super) fn read(file: &Path, writers: &Writers) -> Reading {
    try_read(file, writers).unwrap_or_else(|reading| reading)
}

/// `Err` is what to report instead.
fn try_read(file: &Path, writers: &Writers) -> Result<Reading, Reading> {
    let (folder, name) = object_names(file)
        .ok_or_else(|| Reading::Unreadable("it is not on a drive of this computer".into()))?;
    let folder = open_folder(&folder).map_err(|status| failed(status, false))?;
    let file = open(folder.0, &name, FILE_GENERIC_READ, FILE_NON_DIRECTORY_FILE)
        .map_err(|status| failed(status, true))?;
    let bytes = contents(&file)?;

    if writers.anyone {
        return Ok(Reading::Read(FileRead {
            bytes,
            ..FileRead::default()
        }));
    }
    let mut who = Changers::default();
    let user = asked_about(writers.user);
    let own_sid = own_sid();
    let mut judge = |handle: &Handle, changes: u32| {
        judge(
            handle.0,
            &FILES,
            changes,
            user.as_ref(),
            own_sid.as_deref(),
            &mut who,
        );
    };
    judge(&file, CHANGES_FILE);
    judge(&folder, CHANGES_FOLDER);
    // A link: what it leads to can be swapped in the folder that is in.
    if let (Some(way), Some(here)) = (final_path(&file), final_path(&folder)) {
        let parent = way.rsplit_once('\\').map_or("", |(parent, _)| parent);
        if !parent.eq_ignore_ascii_case(&here) {
            match open_folder(parent) {
                Ok(parent) => judge(&parent, CHANGES_FOLDER),
                Err(_) => add(&mut who.changeable_by, Account::Unknown),
            }
        }
    }
    Ok(Reading::Read(FileRead {
        bytes,
        changeable_by: who.changeable_by,
        others: who.others,
    }))
}

/// Who can change what the registry key `key` holds. The keys above it are
/// not looked at, as the folders above the policy file's are not.
pub(super) fn judge_key(key: HKEY, user: AskUser) -> Changers {
    let mut who = Changers::default();
    let user = asked_about(user);
    judge(
        key,
        &KEYS,
        CHANGES_KEY,
        user.as_ref(),
        own_sid().as_deref(),
        &mut who,
    );
    who
}

/// The folder of `file` as the object manager names it, by the computer's
/// own drive letters, and the file's name in it.
fn object_names(file: &Path) -> Option<(String, String)> {
    let file = std::path::absolute(file).ok()?;
    let folder = file.parent()?.to_str()?;
    let name = file.file_name()?.to_str()?;
    let mut start = folder.chars();
    let on_a_drive = start.next()?.is_ascii_alphabetic()
        && start.next() == Some(':')
        && start.next() == Some('\\');
    on_a_drive.then(|| (format!(r"\GLOBAL??\{folder}"), name.to_owned()))
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle this holds, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

fn open_folder(name: &str) -> Result<Handle, NTSTATUS> {
    open(
        ptr::null_mut(),
        name,
        READ_CONTROL | SYNCHRONIZE | FILE_READ_ATTRIBUTES,
        FILE_DIRECTORY_FILE,
    )
}

/// Opens what is there, `name` counted from `root` (or whole), and never
/// waits for who holds an oplock on it: with one being broken the call
/// succeeds all the same.
fn open(
    root: HANDLE,
    name: &str,
    access: u32,
    kind: NTCREATEFILE_CREATE_OPTIONS,
) -> Result<Handle, NTSTATUS> {
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    let length = u16::try_from(wide.len() * 2).map_err(|_| STATUS_OBJECT_NAME_NOT_FOUND)?;
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root,
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: ptr::null(),
        SecurityQualityOfService: ptr::null(),
    };
    let mut handle: HANDLE = ptr::null_mut();
    let mut status_block = IO_STATUS_BLOCK::default();
    // SAFETY: the name and the structures live through the call, and with
    // the synchronous option nothing is written to them after it.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut status_block,
            ptr::null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            kind | FILE_SYNCHRONOUS_IO_NONALERT | FILE_COMPLETE_IF_OPLOCKED,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        Err(status)
    } else {
        Ok(Handle(handle))
    }
}

/// What a failed opening means; `folder`: the folder is there.
fn failed(status: NTSTATUS, folder: bool) -> Reading {
    // SAFETY: a plain conversion.
    let reason = || {
        io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32).to_string()
    };
    match status {
        STATUS_OBJECT_NAME_NOT_FOUND
        | STATUS_OBJECT_PATH_NOT_FOUND
        | STATUS_NO_SUCH_FILE
        | STATUS_NOT_A_DIRECTORY
        // Deleted, and somebody still has it open.
        | STATUS_DELETE_PENDING => Reading::Absent { folder },
        STATUS_FILE_IS_A_DIRECTORY => Reading::Unreadable("it is a folder, not a file".into()),
        STATUS_SHARING_VIOLATION | STATUS_FILE_LOCK_CONFLICT => Reading::KeptAway {
            reason: reason(),
            exists: true,
        },
        STATUS_INSUFFICIENT_RESOURCES
        | STATUS_INSUFF_SERVER_RESOURCES
        | STATUS_TOO_MANY_OPENED_FILES
        | STATUS_NO_MEMORY
        | STATUS_QUOTA_EXCEEDED
        | STATUS_PAGEFILE_QUOTA
        | STATUS_WORKING_SET_QUOTA
        | STATUS_COMMITMENT_LIMIT => Reading::KeptAway {
            reason: reason(),
            exists: false,
        },
        _ => Reading::Unreadable(reason()),
    }
}

/// Everything in `file`, read through a mapping.
fn contents(file: &Handle) -> Result<Vec<u8>, Reading> {
    let size = size_of(file)?;
    if size > MAX_FILE_BYTES as u64 {
        return Err(Reading::Unreadable("it is larger than 256 KiB".into()));
    }
    // An empty file cannot be mapped.
    if size == 0 {
        return Ok(Vec::new());
    }
    match mapped(file, size as usize) {
        Ok(bytes) => Ok(bytes),
        // Written while it was read: worth another look at once.
        Err(error) if size_of(file).ok() != Some(size) => Err(Reading::KeptAway {
            reason: error.to_string(),
            exists: true,
        }),
        Err(error) => Err(match error.raw_os_error().map(|code| code as u32) {
            Some(
                ERROR_NOT_ENOUGH_MEMORY
                | ERROR_OUTOFMEMORY
                | ERROR_NOT_ENOUGH_QUOTA
                | ERROR_NO_SYSTEM_RESOURCES
                | ERROR_WORKING_SET_QUOTA
                | ERROR_COMMITMENT_LIMIT,
            ) => Reading::KeptAway {
                reason: error.to_string(),
                exists: true,
            },
            _ => Reading::Unreadable(error.to_string()),
        }),
    }
}

fn size_of(file: &Handle) -> Result<u64, Reading> {
    let mut size = 0i64;
    // SAFETY: an open file and a valid out pointer.
    if unsafe { GetFileSizeEx(file.0, &mut size) } == 0 {
        return Err(Reading::Unreadable(io::Error::last_os_error().to_string()));
    }
    Ok(size.max(0) as u64)
}

/// The first `size` bytes of `file` through a mapping. A disk error in a
/// mapping is an exception where it is read; `ReadProcessMemory` on this
/// process makes an error code of it.
fn mapped(file: &Handle, size: usize) -> io::Result<Vec<u8>> {
    // SAFETY: an open file; the name and the rights are left out.
    let mapping =
        unsafe { CreateFileMappingW(file.0, ptr::null(), PAGE_READONLY, 0, 0, ptr::null()) };
    if mapping.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mapping = Handle(mapping);
    // SAFETY: the mapping just made; the view is taken down below.
    let view = unsafe { MapViewOfFile(mapping.0, FILE_MAP_READ, 0, 0, size) };
    if view.Value.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut bytes = vec![0u8; size];
    let mut copied = 0usize;
    // SAFETY: the buffer holds `size` bytes; what cannot be read of the
    // view fails the call.
    let result = unsafe {
        let done = ReadProcessMemory(
            GetCurrentProcess(),
            view.Value.cast_const(),
            bytes.as_mut_ptr().cast(),
            size,
            &mut copied,
        );
        // Before anything else changes it.
        let error = io::Error::last_os_error();
        UnmapViewOfFile(view);
        if done == 0 || copied != size {
            Err(error)
        } else {
            Ok(())
        }
    };
    result.map(|()| bytes)
}

/// The path `handle` was opened by once every link is followed, by the
/// volume's own name.
fn final_path(handle: &Handle) -> Option<String> {
    let mut buffer = vec![0u16; 512];
    loop {
        // SAFETY: the buffer holds as many characters as it is said to.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                handle.0,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                VOLUME_NAME_NT | FILE_NAME_OPENED,
            )
        } as usize;
        match length {
            0 => return None,
            length if length < buffer.len() => {
                return Some(String::from_utf16_lossy(&buffer[..length]))
            }
            length => buffer.resize(length + 1, 0),
        }
    }
}

/// Adds to `who` those who may do `changes` to what `handle`, a `kind`, is
/// of. `user` is asked with `AccessCheck`; the groups everybody is in, and
/// all others, are found in the list of rights.
fn judge(
    handle: HANDLE,
    kind: &Kind,
    changes: u32,
    user: Option<&Handle>,
    own_sid: Option<&str>,
    who: &mut Changers,
) {
    let mut owner: PSID = ptr::null_mut();
    let mut rights: *mut ACL = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: valid out pointers; the descriptor is freed below, and
    // `owner` and `rights` point into it.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            kind.object,
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut rights,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 || descriptor.is_null() {
        add(&mut who.changeable_by, Account::Unknown);
        return;
    }
    if user.is_some_and(|user| may(user, descriptor, kind, changes)) {
        add(&mut who.changeable_by, Account::ThisUser);
    }
    if rights.is_null() {
        // No list at all: everything is allowed to everybody.
        add(&mut who.changeable_by, Account::Everyone);
    } else {
        // SAFETY: the list of the descriptor, which still lives.
        for sid in unsafe { with_rights(rights, kind, changes) } {
            place(&sid, own_sid, user.is_some(), who);
        }
    }
    // Whoever owns it can always give themselves the rights.
    // SAFETY: the descriptor's owner.
    if let Some(sid) = unsafe { sid_text(owner) } {
        place(&sid, own_sid, user.is_some(), who);
    }
    // SAFETY: allocated by `GetSecurityInfo`.
    unsafe { LocalFree(descriptor) };
}

/// Puts the account `sid`, which can change the policy, where it belongs.
fn place(sid: &str, own_sid: Option<&str>, user_asked: bool, who: &mut Changers) {
    const EXPECTED: [&str; 5] = [
        // SYSTEM, Administrators and the Windows installer's own account.
        "S-1-5-18",
        "S-1-5-32-544",
        "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
        // Stand for the owner, who is looked at as such.
        "S-1-3-0",
        "S-1-3-4",
    ];
    let everybody = match sid {
        "S-1-1-0" => Some(Account::Everyone),
        "S-1-5-32-545" => Some(Account::WellKnown("Users")),
        "S-1-5-11" => Some(Account::WellKnown("Authenticated Users")),
        "S-1-5-4" => Some(Account::WellKnown("INTERACTIVE")),
        _ if sid.starts_with("S-1-5-21-") && sid.ends_with("-513") => {
            Some(Account::WellKnown("Domain Users"))
        }
        _ => None,
    };
    if let Some(everybody) = everybody {
        add(&mut who.changeable_by, everybody);
    } else if !EXPECTED.contains(&sid) && !(user_asked && own_sid == Some(sid)) {
        add(&mut who.others, Account::Sid(sid.to_owned()));
    }
}

/// The accounts a list of rights lets do any of `changes`, an account's own
/// refusals before it counted.
///
/// # Safety
///
/// `rights` is a valid access control list.
unsafe fn with_rights(rights: *const ACL, kind: &Kind, changes: u32) -> Vec<String> {
    let mut refused: Vec<(String, u32)> = Vec::new();
    let mut found = Vec::new();
    for index in 0..u32::from((*rights).AceCount) {
        let mut entry: *mut c_void = ptr::null_mut();
        if GetAce(rights, index, &mut entry) == 0 {
            continue;
        }
        // Allowing and refusing entries have one shape.
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        let header = (*entry).Header;
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        let says = u32::from(header.AceType);
        let allows = says == ACCESS_ALLOWED_ACE_TYPE || says == ACCESS_ALLOWED_CALLBACK_ACE_TYPE;
        if !allows && says != ACCESS_DENIED_ACE_TYPE {
            continue;
        }
        let mut mask = (*entry).Mask;
        MapGenericMask(&mut mask, &kind.rights);
        let sid = ptr::addr_of!((*entry).SidStart).cast_mut().cast::<c_void>();
        let Some(sid) = sid_text(sid) else { continue };
        if allows {
            let refused = refused
                .iter()
                .filter(|(who, _)| *who == sid)
                .fold(0, |all, (_, mask)| all | mask);
            if mask & changes & !refused != 0 {
                found.push(sid);
            }
        } else {
            refused.push((sid, mask));
        }
    }
    found
}

/// Whether the person `user` stands for may do any of `changes`.
fn may(user: &Handle, descriptor: PSECURITY_DESCRIPTOR, kind: &Kind, changes: u32) -> bool {
    let mut privileges = [0u64; 64];
    let mut length = std::mem::size_of_val(&privileges) as u32;
    let mut granted = 0u32;
    let mut allowed = 0;
    // SAFETY: a descriptor with an owner and a group, a token to ask with,
    // and room for the privileges used.
    let asked = unsafe {
        AccessCheck(
            descriptor,
            user.0,
            MAXIMUM_ALLOWED,
            &kind.rights,
            privileges.as_mut_ptr().cast::<PRIVILEGE_SET>(),
            &mut length,
            &mut granted,
            &mut allowed,
        )
    };
    asked != 0 && allowed != 0 && granted & changes != 0
}

/// A token of the person running the program, as they are without
/// elevation, to ask with; `None` when they are not to be asked about.
fn asked_about(user: AskUser) -> Option<Handle> {
    if user == AskUser::Never {
        return None;
    }
    let token = own_token()?;
    let kind: TOKEN_ELEVATION_TYPE = token_value(&token, TokenElevationType)?;
    if kind == TokenElevationTypeFull && user == AskUser::UnlessAdministrator {
        // Started "as administrator": what they are otherwise counts.
        let linked: TOKEN_LINKED_TOKEN = token_value(&token, TokenLinkedToken)?;
        return to_ask_with(&Handle(linked.LinkedToken));
    }
    let asking = to_ask_with(&token)?;
    // An administrator all the time (user account control is off, or this
    // is the system's own account) may write the policy.
    if kind == TokenElevationTypeDefault
        && user == AskUser::UnlessAdministrator
        && is_administrator(&asking)
    {
        return None;
    }
    Some(asking)
}

fn own_token() -> Option<Handle> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: a valid out pointer.
    let opened = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_DUPLICATE,
            &mut token,
        )
    };
    (opened != 0).then(|| Handle(token))
}

/// `AccessCheck` takes only a token made for asking.
fn to_ask_with(token: &Handle) -> Option<Handle> {
    let mut asking: HANDLE = ptr::null_mut();
    // SAFETY: a valid token and out pointer.
    let made = unsafe {
        DuplicateTokenEx(
            token.0,
            TOKEN_QUERY,
            ptr::null(),
            SecurityIdentification,
            TokenImpersonation,
            &mut asking,
        )
    };
    (made != 0).then(|| Handle(asking))
}

fn is_administrator(token: &Handle) -> bool {
    let mut sid = [0u64; (SECURITY_MAX_SID_SIZE as usize).div_ceil(8)];
    let mut size = std::mem::size_of_val(&sid) as u32;
    let mut member = 0;
    // SAFETY: the buffer holds the longest identifier there is.
    unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            ptr::null_mut(),
            sid.as_mut_ptr().cast(),
            &mut size,
        ) != 0
            && CheckTokenMembership(token.0, sid.as_mut_ptr().cast(), &mut member) != 0
            && member != 0
    }
}

/// A piece of information of a fixed size about `token`; `T` is the type
/// Windows gives for `what`.
fn token_value<T: Default>(token: &Handle, what: TOKEN_INFORMATION_CLASS) -> Option<T> {
    let mut value = T::default();
    let size = std::mem::size_of::<T>() as u32;
    let mut length = 0u32;
    // SAFETY: `value` has room for `size` bytes, and any bytes make one (a
    // number or a handle).
    let told = unsafe {
        GetTokenInformation(
            token.0,
            what,
            ptr::addr_of_mut!(value).cast(),
            size,
            &mut length,
        )
    };
    (told != 0).then_some(value)
}

fn own_sid() -> Option<String> {
    let token = own_token()?;
    // More than a TOKEN_USER with the longest identifier takes.
    let mut buffer = [0u64; 32];
    let mut length = 0u32;
    // SAFETY: the buffer is as large as it is said to be, and aligned.
    unsafe {
        let told = GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            std::mem::size_of_val(&buffer) as u32,
            &mut length,
        );
        if told == 0 {
            return None;
        }
        sid_text((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

/// `sid` as text (`S-1-5-18`).
///
/// # Safety
///
/// `sid` is null or points to a valid security identifier.
unsafe fn sid_text(sid: PSID) -> Option<String> {
    let mut text = ptr::null_mut();
    if sid.is_null() || ConvertSidToStringSidW(sid, &mut text) == 0 {
        return None;
    }
    let sid = wide_text(text);
    LocalFree(text.cast());
    Some(sid)
}

/// # Safety
///
/// `text` points to a string that ends with a zero.
unsafe fn wide_text(text: *const u16) -> String {
    let length = (0..).take_while(|&at| *text.add(at) != 0).count();
    String::from_utf16_lossy(std::slice::from_raw_parts(text, length))
}

/// The name of a [`Account::Sid`], `DOMAIN\name`.
pub(super) fn name_of(account: &Account) -> Option<String> {
    let Account::Sid(text) = account else {
        return None;
    };
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let mut sid: PSID = ptr::null_mut();
    // SAFETY: a string that ends with a zero and a valid out pointer.
    if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 {
        return None;
    }
    // Longer than an account's or a domain's name can be.
    let mut name = [0u16; 512];
    let mut domain = [0u16; 512];
    let mut name_length = name.len() as u32;
    let mut domain_length = domain.len() as u32;
    let mut kind: SID_NAME_USE = 0;
    // SAFETY: a valid identifier, and buffers as long as they are said to
    // be; the identifier is freed once.
    let found = unsafe {
        let found = LookupAccountSidW(
            ptr::null(),
            sid,
            name.as_mut_ptr(),
            &mut name_length,
            domain.as_mut_ptr(),
            &mut domain_length,
            &mut kind,
        );
        LocalFree(sid);
        found
    };
    // Nobody by that identifier (any more), or nobody to ask: the
    // identifier itself is shown.
    if found == 0 {
        return None;
    }
    let name = String::from_utf16_lossy(&name[..name_length as usize]);
    let domain = String::from_utf16_lossy(&domain[..domain_length as usize]);
    Some(if domain.is_empty() {
        name
    } else {
        format!("{domain}\\{name}")
    })
}
