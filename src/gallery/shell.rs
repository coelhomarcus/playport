//! What the gallery asks of Windows' shell: show a file in File Explorer,
//! open it in its default app, or move it to the Recycle Bin.

use std::{os::windows::ffi::OsStrExt, path::Path};

use anyhow::{Result, bail};
use windows::{
    Win32::UI::{
        Shell::{
            FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
            SHFILEOPSTRUCTW, SHFileOperationW, ShellExecuteW,
        },
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
    core::{HSTRING, PCWSTR, w},
};

/// Opens File Explorer on the file's folder with the file selected.
pub fn show_in_folder(path: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()?;
    Ok(())
}

/// Opens the file in the app Windows uses for its type.
pub fn open(path: &Path) -> Result<()> {
    // SAFETY: the strings live through the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(path.as_os_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Values above 32 mean success.
    if result.0 as usize <= 32 {
        bail!(
            "Windows could not open the file (error {})",
            result.0 as usize
        );
    }
    Ok(())
}

/// Moves the file to the Recycle Bin, without the shell's own dialogs.
pub fn trash(path: &Path) -> Result<()> {
    // The list of paths ends with an empty one.
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0, 0]);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    // SAFETY: the operation and its path list live through the call.
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 {
        bail!("Windows could not move the file to the Recycle Bin (error {code:#x})");
    }
    if operation.fAnyOperationsAborted.as_bool() {
        bail!("Moving the file to the Recycle Bin was cancelled");
    }
    Ok(())
}
