use crate::disk::{err, invalid, name, Fault, R};
pub use crate::root_picker::pick;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::{
    ffi::OsString,
    fs::{self, File},
    io,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    Storage::FileSystem::*,
    System::{Diagnostics::ToolHelp::*, Threading::*},
};
pub(crate) type ProjectLock = OwnedHandle;

// Only used after Windows denied access. The directory ACL alone cannot tell
// whether a portable executable inherited a low mandatory integrity label.
#[cfg(feature = "portable")]
pub(crate) fn low_integrity() -> bool {
    use windows_sys::Win32::{
        Security::{
            GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
            SECURITY_MAX_SID_SIZE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        },
        System::SystemServices::SECURITY_MANDATORY_MEDIUM_RID,
    };
    #[repr(C)]
    struct LabelBuffer {
        label: TOKEN_MANDATORY_LABEL,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    // GetTokenInformation returns the label and its SID in the same aligned
    // buffer. Read the RID before either the buffer or the token is dropped.
    unsafe {
        let mut raw = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 {
            return false;
        }
        let token = OwnedHandle::from_raw_handle(raw);
        let mut buf = std::mem::MaybeUninit::<LabelBuffer>::uninit();
        let mut len = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            buf.as_mut_ptr().cast(),
            std::mem::size_of::<LabelBuffer>() as u32,
            &mut len,
        ) == 0
        {
            return false;
        }
        let sid = (*buf.as_ptr()).label.Label.Sid;
        !sid.is_null()
            && *GetSidSubAuthorityCount(sid) == 1
            && *GetSidSubAuthority(sid, 0) < SECURITY_MANDATORY_MEDIUM_RID as u32
    }
}

// A project can be opened from different portable copies, with different
// profile and temporary directories. Keep the reservation in Windows instead.
pub(crate) fn reserve_project(root: &Path) -> R<OwnedHandle> {
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
        System::Threading::CreateMutexW,
    };
    let name: Vec<u16> = format!(r"Global\FileMind.Project.{}", key(root)?)
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // We only need object existence, never thread-affine mutex ownership.
    let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    if existing {
        return err("INDEX_BUSY", "该项目已由另一窗口打开");
    }
    Ok(handle)
}

pub fn safe(s: &str) -> R<()> {
    let u = s.to_uppercase();
    let stem = u.split('.').next().unwrap_or("").trim_end();
    if s.is_empty()
        || s.ends_with(['.', ' '])
        || s.chars().any(|c| c < ' ' || r#"\/:*?"<>|"#.contains(c))
        || u.starts_with(".FILEMIND")
        || matches!(stem, "AUX" | "PRN" | "CON" | "NUL" | "CONIN$" | "CONOUT$")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().count() == 4
            && "0123456789¹²³".contains(stem.chars().last().unwrap()))
    {
        return err(
            "INVALID_ARGUMENT",
            "名称包含 Windows 保留字、路径或非法字符",
        );
    }
    Ok(())
}

pub fn normal(p: &Path) -> R<fs::Metadata> {
    let m = fs::symlink_metadata(p)?;
    if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return err("UNSAFE_LINK", "不能处理符号链接或目录联接");
    }
    Ok(m)
}
pub fn key(p: &Path) -> R<String> {
    opened_key(&identity_handle(p)?)
}
pub(crate) fn identity_handle(p: &Path) -> R<File> {
    normal(p)?;
    Ok(File::options()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(p)?)
}
pub(crate) fn opened_key(f: &File) -> R<String> {
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return err("UNSAFE_LINK", "不能处理符号链接或目录联接");
    }
    Ok(handle_key(&info))
}
pub fn handle_key(info: &BY_HANDLE_FILE_INFORMATION) -> String {
    format!(
        "{:x}-{:08x}{:08x}-{:x}{:08x}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    )
}

pub fn open_read(path: &Path) -> R<File> {
    Ok(File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?)
}

// Windows MoveFileW fails if destination already exists, including in a race after preview.
pub(crate) fn move_new(a: &Path, b: &Path) -> R<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileW(wide(a).as_ptr(), wide(b).as_ptr())
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

pub fn reveal(path: &Path) -> R<()> {
    let clean = path
        .to_str()
        .ok_or_else(invalid)?
        .trim_start_matches(r"\\?\");
    std::process::Command::new("explorer.exe")
        .arg(format!("/select,{clean}"))
        .spawn()?;
    Ok(())
}

pub fn open_path(path: &Path) -> R<()> {
    open::that_detached(
        path.to_str()
            .ok_or_else(invalid)?
            .trim_start_matches(r"\\?\"),
    )?;
    Ok(())
}

pub fn double_click_ms() -> u32 {
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() }
}

// Query only executable paths. A protected system process may not be queryable.
pub fn reject_running(source: &Path) -> R<()> {
    let prefix = fs::canonicalize(source)?.to_string_lossy().to_uppercase();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error().into());
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of_val(&e) as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        if ok == 0 {
            let error = io::Error::last_os_error();
            CloseHandle(snap);
            return Err(error.into());
        }
        let mut buf = vec![0u16; 32768];
        while ok != 0 {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, e.th32ProcessID);
            if !h.is_null() {
                let mut size = buf.len() as u32;
                let result = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut size);
                CloseHandle(h);
                if result != 0 {
                    let path = PathBuf::from(OsString::from_wide(&buf[..size as usize]));
                    let full = fs::canonicalize(&path)
                        .unwrap_or_else(|_| PathBuf::from(format!(r"\\?\{}", path.display())));
                    if Path::new(&full.to_string_lossy().to_uppercase())
                        .starts_with(Path::new(&prefix))
                    {
                        CloseHandle(snap);
                        return err(
                            "RUNNING_APP",
                            &format!("{} 正在运行，请关闭后重新导入", name(&path)?),
                        );
                    }
                }
            }
            ok = Process32NextW(snap, &mut e);
        }
        let last = io::Error::last_os_error();
        CloseHandle(snap);
        if last.raw_os_error() != Some(18) {
            return Err(last.into());
        }
    }
    Ok(())
}

// The shell parser expects a DOS path, whereas fs::canonicalize returns
// verbatim paths on Windows. Verify that conversion still names the same item.
pub fn shell_path(path: &Path) -> R<PathBuf> {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(invalid());
    };
    let mut converted = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:\\", drive as char)),
        Prefix::Disk(_) if path.is_absolute() => return Ok(path.to_path_buf()),
        _ => return err("TRASH_UNAVAILABLE", "此位置不支持本地回收站"),
    };
    converted.extend(path.components().skip(2));
    if key(&converted)? != key(path)? {
        return err("SOURCE_CHANGED", "回收站路径与原对象不一致");
    }
    Ok(converted)
}
pub fn recycle(path: &Path) -> R<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::PCWSTR,
        Win32::{
            System::Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL,
                COINIT_APARTMENTTHREADED,
            },
            UI::Shell::{
                FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName,
                FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
            },
        },
    };
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    let from = shell_path(path)?
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let failure = |error: windows::core::Error| {
        Fault(
            "TRASH_UNAVAILABLE",
            format!("Windows 无法保证移入回收站，未允许永久删除：{error}"),
        )
    };
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if initialized.is_err() {
            return err("TRASH_UNAVAILABLE", "无法初始化 Windows 回收站接口");
        }
        let _com = ComGuard;
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(failure)?;
        operation
            .SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOFX_RECYCLEONDELETE
                    | FOF_NOCONFIRMATION
                    | FOF_NOERRORUI
                    | FOF_SILENT,
            )
            .map_err(failure)?;
        let item = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(from.as_ptr()), None)
            .map_err(failure)?;
        let confirmed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sink: windows::Win32::UI::Shell::IFileOperationProgressSink =
            crate::recycle_guard::RecycleGuard(confirmed.clone()).into();
        operation.DeleteItem(&item, &sink).map_err(failure)?;
        operation.PerformOperations().map_err(failure)?;
        if operation
            .GetAnyOperationsAborted()
            .map_err(failure)?
            .as_bool()
        {
            return err("TRASH_UNAVAILABLE", "回收操作已取消");
        }
        if !confirmed.load(std::sync::atomic::Ordering::Acquire) {
            return err("TRASH_UNAVAILABLE", "Windows 未返回回收站中的对象");
        }
    }
    Ok(())
}
