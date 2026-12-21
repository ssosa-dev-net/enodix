//! Git Bash on Windows (#210), found through the installation of Git for
//! Windows. Never by looking for `bash` on the `PATH`: there `bash.exe` is
//! usually WSL's, and Git's installer does not add its own by default.

use std::path::PathBuf;

/// Git for Windows' `bin\bash.exe`, if it is installed: it sets up the
/// environment Git Bash has (`MSYSTEM`, the `PATH`) and runs in the console
/// it is started in, where `git-bash.exe` would open a window of its own.
pub(super) fn find() -> Option<PathBuf> {
    bash_in(registered().into_iter().chain(usual_folders()))
}

/// The first of `folders` that holds `bin\bash.exe`, as a path to it.
fn bash_in(folders: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    folders
        .into_iter()
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("bin").join("bash.exe"))
        .find(|bash| bash.is_file())
}

/// Where Git for Windows is installed when the registry does not say: for
/// everyone, for this user, or by Scoop.
fn usual_folders() -> Vec<PathBuf> {
    [
        ("ProgramW6432", "Git"),
        ("ProgramFiles", "Git"),
        ("ProgramFiles(x86)", "Git"),
        ("LOCALAPPDATA", r"Programs\Git"),
        ("USERPROFILE", r"scoop\apps\git\current"),
    ]
    .into_iter()
    .filter_map(|(variable, below)| Some(PathBuf::from(std::env::var_os(variable)?).join(below)))
    .collect()
}

/// The folders its installer wrote to the registry (`InstallPath` of
/// `SOFTWARE\GitForWindows`): for this user, then for the computer, each in
/// the 64-bit and the 32-bit view.
#[cfg(windows)]
fn registered() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY,
    };
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .flat_map(|hive| {
            [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY].map(|view| install_path(hive, view))
        })
        .flatten()
        .collect()
}

#[cfg(not(windows))]
fn registered() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(windows)]
fn install_path(
    hive: windows_sys::Win32::System::Registry::HKEY,
    view: windows_sys::Win32::System::Registry::REG_ROUTINE_FLAGS,
) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::core::w;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};

    // Room for any path (32,767 characters and the null).
    let mut value = vec![0u16; 32 * 1024];
    let mut bytes = (value.len() * 2) as u32;
    // SAFETY: the names are null-terminated constants, `value` holds
    // `bytes` bytes, and the type written to is optional (null).
    let code = unsafe {
        RegGetValueW(
            hive,
            w!("SOFTWARE\\GitForWindows"),
            w!("InstallPath"),
            RRF_RT_REG_SZ | view,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if code != ERROR_SUCCESS {
        return None;
    }
    let end = value.iter().position(|unit| *unit == 0)?;
    Some(std::ffi::OsString::from_wide(&value[..end]).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_first_folder_that_holds_a_bash() {
        let temp = tempfile::TempDir::new().unwrap();
        let (gone, git) = (temp.path().join("gone"), temp.path().join("Git"));
        std::fs::create_dir_all(git.join("bin")).unwrap();
        assert_eq!(bash_in([gone.clone(), git.clone()]), None);

        let bash = git.join("bin").join("bash.exe");
        std::fs::write(&bash, "").unwrap();
        assert_eq!(bash_in([gone, "relative".into(), git]), Some(bash));
    }
}
