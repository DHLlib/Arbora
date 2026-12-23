use crate::disk::R;
use std::{
    ffi::OsStr,
    os::windows::{ffi::OsStrExt, ffi::OsStringExt},
    path::PathBuf,
    ptr,
};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RPC_E_CHANGED_MODE},
    System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
        COINIT_DISABLE_OLE1DDE,
    },
    UI::{
        Shell::{
            SHBrowseForFolderW, SHGetFolderPathW, SHGetPathFromIDListW, BFFM_INITIALIZED,
            BFFM_SETSELECTIONW, BIF_EDITBOX, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
            CSIDL_PERSONAL,
        },
        WindowsAndMessaging::SendMessageW,
    },
};

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn documents() -> Option<PathBuf> {
    let mut buffer = [0u16; 260];
    let result = unsafe {
        SHGetFolderPathW(
            ptr::null_mut(),
            CSIDL_PERSONAL as i32,
            ptr::null_mut(),
            0,
            buffer.as_mut_ptr(),
        )
    };
    if result < 0 {
        return None;
    }
    let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(0);
    (length > 0).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length])))
}

unsafe extern "system" fn browse_callback(
    window: HWND,
    message: u32,
    _parameter: LPARAM,
    data: LPARAM,
) -> i32 {
    if message == BFFM_INITIALIZED && data != 0 {
        SendMessageW(window, BFFM_SETSELECTIONW, 1, data);
    }
    0
}

fn obtain(owner: HWND, initial: Option<&OsStr>) -> Option<PathBuf> {
    let initialized = unsafe {
        CoInitializeEx(
            ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    if initialized < 0 && initialized != RPC_E_CHANGED_MODE {
        return None;
    }

    let detail = wide(OsStr::new("选择要由 FileMind 解析和整理的根文件夹"));
    let initial = initial.map(wide);
    let mut display = [0u16; 260];
    let browse = BROWSEINFOW {
        hwndOwner: owner,
        pidlRoot: ptr::null_mut(),
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: detail.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX,
        lpfn: Some(browse_callback),
        lParam: initial
            .as_ref()
            .map_or(0, |path| path.as_ptr() as LPARAM),
        iImage: 0,
    };
    let list = unsafe { SHBrowseForFolderW(&browse) };
    let result = if list.is_null() {
        None
    } else {
        let mut selected = [0u16; 260];
        let ok = unsafe { SHGetPathFromIDListW(list, selected.as_mut_ptr()) };
        unsafe { CoTaskMemFree(list.cast()) };
        if ok == 0 {
            None
        } else {
            let length = selected
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(selected.len());
            (length > 0).then(|| {
                PathBuf::from(std::ffi::OsString::from_wide(&selected[..length]))
            })
        }
    };
    if initialized >= 0 {
        unsafe { CoUninitialize() };
    }
    result
}

pub fn pick(app: &AppHandle) -> R<Option<PathBuf>> {
    // Selecting an arbitrary recent path makes Explorer expand that branch
    // before the window appears, which costs seconds on a cold shell. Starting
    // from the well-known Documents folder keeps every picker click responsive.
    let initial = documents().map(|path| path.into_os_string());
    // This command runs on a blocking worker outside the project lock. Creating
    // the legacy folder browser here gives it its own STA message loop and avoids
    // waiting behind UI-thread work. Passing the window as owner keeps it modal
    // and in front of FileMind even though the calling threads are different.
    let owner = app
        .get_webview_window("main")
        .and_then(|window| window.hwnd().ok())
        .map_or(ptr::null_mut(), |window| window.0);
    Ok(obtain(owner, initial.as_deref()))
}
