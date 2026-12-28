//! Minimal Win32 operations unavailable in std. No source code or path is passed to a shell.
use crate::source::{DENIED, Result};
use std::{
    fs::OpenOptions,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SE_FILE_OBJECT, SetSecurityInfo,
        },
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, GetDriveTypeW, READ_CONTROL,
        WRITE_DAC,
    },
    System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
};

pub fn local_drive(letter: u8) -> bool {
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a live, NUL-terminated UTF-16 drive root.
    matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK
    )
}

pub fn owner_only(dir: &Path) -> Result<()> {
    let handle = OpenOptions::new()
        .access_mode(WRITE_DAC | READ_CONTROL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)
        .map_err(|_| DENIED)?;
    let meta = handle.metadata().map_err(|_| DENIED)?;
    if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
        return Err(DENIED);
    }
    // Protected DACL: only OWNER RIGHTS, inherited by child files and directories.
    let sddl = windows_sys::core::w!("D:P(A;OICI;FA;;;OW)");
    let mut descriptor = null_mut();
    let mut acl = null_mut();
    let (mut present, mut defaulted) = (0, 0);
    // SAFETY: Win32 initializes descriptor from a static UTF-16 string. The ACL borrows
    // that allocation until SetSecurityInfo returns. Free it once on every success path.
    let ok = unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl,
            1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(DENIED);
        }
        let applied = GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted)
            != 0
            && present != 0
            && !acl.is_null()
            && SetSecurityInfo(
                handle.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                acl,
                null(),
            ) == 0;
        LocalFree(descriptor);
        applied
    };
    ok.then_some(()).ok_or(DENIED)
}
