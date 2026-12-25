//! Whether a folder is on a network share, where the system may not report
//! what another computer writes (#543).

use std::path::Path;

/// Whether `folder` is on a file system whose files others can change
/// without this system seeing it. False when it cannot be told (the folder
/// is out of reach), and on systems other than Linux and Windows.
#[cfg(target_os = "linux")]
pub(super) fn is_on_share(folder: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: the structure is plain data, filled in by the call; the path
    // ends with a NUL and outlives the call.
    let mut info: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(path.as_ptr(), &mut info) } != 0 {
        return false;
    }
    // Its type differs from one processor to another; the numbers are 32
    // bits wide, and some have the highest bit set.
    #[allow(clippy::unnecessary_cast)]
    is_share_type(info.f_type as u32)
}

/// Whether `kind` (`statfs`'s `f_type`) is a network file system, or one
/// that shows another system's files. FUSE is among them, as sshfs, rclone
/// and the desktops' own mounts of shares are FUSE: a local one of its (an
/// NTFS disk) is only compared for nothing.
#[cfg(target_os = "linux")]
fn is_share_type(kind: u32) -> bool {
    matches!(
        kind,
        0x6969 // NFS
            | 0xff53_4d42 // SMB (cifs)
            | 0xfe53_4d42 // SMB 2 and later
            | 0x517b // SMB (smbfs)
            | 0x6573_5546 // FUSE
            | 0x0102_1997 // 9p: a Windows drive in WSL, a virtual machine's
            | 0x786f_4256 // VirtualBox shared folders
            | 0x00c3_6400 // Ceph
            | 0x5346_414f // AFS (OpenAFS)
            | 0x6b41_4653 // AFS (the kernel's)
            | 0x0bd0_0bd0 // Lustre
            | 0x4750_4653 // GPFS
            | 0x1983_0326 // BeeGFS
            | 0x0116_1970 // GFS2
            | 0x7461_636f // OCFS2
            | 0x7375_7245 // Coda
    )
}

#[cfg(windows)]
pub(super) fn is_on_share(folder: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
    /// `GetDriveTypeW`'s answer for a network drive.
    const DRIVE_REMOTE: u32 = 4;
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    // The volume's path is no longer than the folder's, but for a relative
    // one.
    let mut volume = vec![0u16; path.len() + 260];
    // SAFETY: both are NUL-terminated buffers that outlive the calls, and
    // the length given is the buffer's.
    unsafe {
        GetVolumePathNameW(path.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) != 0
            && GetDriveTypeW(volume.as_ptr()) == DRIVE_REMOTE
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn is_on_share(_folder: &Path) -> bool {
    false
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn network_file_systems_are_told_from_local_ones() {
        // /proc and a folder that is not there: never a share.
        assert!(!is_on_share(Path::new("/proc")));
        assert!(!is_on_share(Path::new("/enodix-test-not-there")));
        // As `statfs(2)` lists them: ext4, btrfs, xfs, tmpfs, overlayfs.
        for local in [0xef53, 0x9123_683e, 0x5846_5342, 0x0102_1994, 0x794c_7630] {
            assert!(!is_share_type(local), "{local:#x}");
        }
        for share in [0x6969, 0xff53_4d42, 0xfe53_4d42, 0x6573_5546, 0x0102_1997] {
            assert!(is_share_type(share), "{share:#x}");
        }
    }
}
