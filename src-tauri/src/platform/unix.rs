//! Native Linux and macOS filesystem and desktop integration.
use crate::disk::{err, invalid, Fault, R};
use std::{
    ffi::CString,
    fs::{self, File, Metadata},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    process::Command,
};

pub fn safe(s: &str) -> R<()> {
    // v1 stores single UTF-8 path components and forbids ':' and '\'.
    // Keep real Unix names (including trailing dots) without sanitizing them.
    if s.trim().is_empty()
        || matches!(s, "." | "..")
        || s.contains(['/', '\\', ':'])
        || s.chars().any(char::is_control)
        || s.get(..9)
            .is_some_and(|p| p.eq_ignore_ascii_case(".filemind"))
    {
        return err(
            "INVALID_ARGUMENT",
            "索引不支持此名称或路径，或名称使用了 FileMind 保留前缀",
        );
    }
    Ok(())
}

fn checked(meta: Metadata) -> R<Metadata> {
    if !meta.is_file() && !meta.is_dir() {
        return err("UNSAFE_LINK", "不能处理符号链接、设备或其他特殊文件");
    }
    Ok(meta)
}

pub fn normal(path: &Path) -> R<Metadata> {
    checked(fs::symlink_metadata(path)?)
}

pub fn metadata_key(meta: &Metadata) -> String {
    // ctime and mtime change across ordinary writes and moves. Use birth
    // time where the volume provides it, and keep hard links equivalent.
    let mut value = format!(
        "unix:{}:{:x}:{:x}",
        std::env::consts::OS,
        meta.dev(),
        meta.ino()
    );
    if let Ok(created) = meta.created() {
        use std::fmt::Write;
        let since = created.duration_since(std::time::UNIX_EPOCH);
        match since {
            Ok(t) => write!(value, ":{:x}", t.as_nanos()).unwrap(),
            Err(e) => write!(value, ":-{:x}", e.duration().as_nanos()).unwrap(),
        }
    }
    value
}

pub fn key(path: &Path) -> R<String> {
    Ok(metadata_key(&normal(path)?))
}

pub fn opened_key(file: &File) -> R<String> {
    Ok(metadata_key(&checked(file.metadata()?)?))
}

fn open_checked(path: &Path, flags: i32) -> R<File> {
    let expected = key(path)?;
    let file = File::options()
        .read(true)
        .custom_flags(flags | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if opened_key(&file)? != expected {
        return err("SOURCE_CHANGED", "打开时文件身份发生变化");
    }
    Ok(file)
}

pub fn open_read(path: &Path) -> R<File> {
    open_checked(path, 0)
}

pub fn open_directory(path: &Path) -> R<File> {
    open_checked(path, libc::O_DIRECTORY)
}

pub fn identity_handle(path: &Path) -> R<File> {
    #[cfg(target_os = "linux")]
    let flags = libc::O_PATH;
    #[cfg(target_os = "macos")]
    let flags = libc::O_EVTONLY;
    open_checked(path, flags)
}

pub type ProjectLock = File;

pub fn reserve_project(root: &Path) -> R<ProjectLock> {
    // Lock the directory itself, even before first binding. Never interfere
    // with SQLite's process-scoped record locks on the index file.
    let dir = open_directory(root)?;
    if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::WouldBlock {
            return err("INDEX_BUSY", "该项目已由另一窗口打开");
        }
        return Err(e.into());
    }
    Ok(dir)
}

pub fn move_new(from: &Path, to: &Path) -> R<()> {
    let c_path = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| invalid());
    let from = c_path(from)?;
    let to = c_path(to)?;
    // Make existence and volume checks part of the rename itself. No fallback
    // to rename(), copy/delete or a racy check-then-rename on older volumes.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result != 0 {
        let e = io::Error::last_os_error();
        return match e.raw_os_error() {
            Some(libc::EXDEV) => err("IO_ERROR", "不能跨卷原子移动，原件保留在原位置"),
            Some(libc::ENOSYS | libc::EOPNOTSUPP | libc::EINVAL) => {
                err("IO_ERROR", "系统或卷不支持此次无覆盖移动，已停止操作")
            }
            _ => Err(e.into()),
        };
    }
    Ok(())
}

pub fn reject_running(source: &Path) -> R<()> {
    let source = fs::canonicalize(source)?;
    let check = |exe: &Path| -> R<()> {
        if exe.starts_with(&source) {
            return err("RUNNING_APP", "来源中有正在运行的程序，请关闭后重新导入");
        }
        Ok(())
    };
    check(&std::env::current_exe()?)?;
    // As on Windows, protected processes may not expose executable paths.
    #[cfg(target_os = "linux")]
    if let Ok(processes) = fs::read_dir("/proc") {
        for entry in processes.flatten() {
            if entry.file_name().as_bytes().iter().all(u8::is_ascii_digit) {
                if let Ok(exe) = fs::read_link(entry.path().join("exe")) {
                    check(&exe)?;
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::OsStr;
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count > 0 {
            let mut pids = vec![0i32; count as usize + 128];
            let used = unsafe {
                libc::proc_listallpids(
                    pids.as_mut_ptr().cast(),
                    std::mem::size_of_val(&pids[..]) as i32,
                )
            };
            let mut buf = [0u8; 4096];
            for pid in pids.into_iter().take(used.max(0) as usize) {
                let n =
                    unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
                if n > 0 {
                    check(Path::new(OsStr::from_bytes(&buf[..n as usize])))?;
                }
            }
        }
    }
    Ok(())
}

pub fn pick(app: &tauri::AppHandle) -> R<Option<PathBuf>> {
    use tauri::Manager;
    let mut dialog = rfd::FileDialog::new().set_title("选择 FileMind 项目根文件夹");
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    Ok(dialog.pick_folder())
}

pub fn shell_path(path: &Path) -> R<PathBuf> {
    normal(path)?;
    if !path.is_absolute() || fs::canonicalize(path)? != path {
        return err("SOURCE_CHANGED", "系统操作前路径发生变化");
    }
    Ok(path.to_owned())
}

pub fn open_path(path: &Path) -> R<()> {
    let path = shell_path(path)?;
    let meta = normal(&path)?;
    #[cfg(target_os = "macos")]
    if meta.is_dir()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        return err("FORBIDDEN", "应用程序包仅支持在访达中定位");
    }
    if meta.is_file() && meta.mode() & 0o111 != 0 {
        return err("FORBIDDEN", "可执行文件仅支持在文件管理器中定位");
    }
    open::that_detached(path)?;
    Ok(())
}

pub fn reveal(path: &Path) -> R<()> {
    let path = shell_path(path)?;
    #[cfg(target_os = "macos")]
    if Command::new("/usr/bin/open")
        .arg("-R")
        .arg(&path)
        .status()?
        .success()
    {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        let uri = url::Url::from_file_path(&path).map_err(|_| invalid())?;
        let uris = serde_json::json!([uri.as_str()]).to_string();
        if Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--timeout",
                "3",
                "--dest",
                "org.freedesktop.FileManager1",
                "--object-path",
                "/org/freedesktop/FileManager1",
                "--method",
                "org.freedesktop.FileManager1.ShowItems",
                &uris,
                "",
            ])
            .output()
            .is_ok_and(|out| out.status.success())
        {
            return Ok(());
        }
    }
    // Desktops without a selection API can still show the containing folder.
    open_path(path.parent().unwrap_or(&path))
}

pub fn recycle(path: &Path) -> R<()> {
    let path = shell_path(path)?;
    #[cfg(target_os = "linux")]
    let result = Command::new("gio")
        .args(["trash", "--"])
        .arg(&path)
        .output();
    #[cfg(target_os = "macos")]
    let result = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", r#"
            ObjC.import('Foundation')
            function run(argv) {
                const url = $.NSURL.fileURLWithPath(argv[0])
                if (!$.NSFileManager.defaultManager.trashItemAtURLResultingItemURLError(url, null, null))
                    throw Error('Trash unavailable')
            }"#])
        .arg(&path).output();
    check_recycle(&path, result)
}

pub(crate) fn check_recycle(path: &Path, result: io::Result<std::process::Output>) -> R<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if result.is_ok_and(|out| out.status.success()) {
                return Ok(());
            }
            err(
                "REPAIR_REQUIRED",
                "系统回收结果未知，请核对原位置和系统回收站",
            )
        }
        Err(e) => Err(e.into()),
        Ok(_) => err(
            "TRASH_UNAVAILABLE",
            "无法确认移入系统回收站，未允许永久删除",
        ),
    }
}

#[cfg(target_os = "linux")]
pub fn double_click_ms() -> u32 {
    // Tauri setup runs on the initialized GTK main thread.
    use std::ffi::{c_char, c_void};
    #[link(name = "gtk-3")]
    extern "C" {
        fn gtk_settings_get_default() -> *mut c_void;
    }
    #[link(name = "gobject-2.0")]
    extern "C" {
        fn g_object_get(object: *mut c_void, name: *const c_char, ...);
    }
    let mut ms = 0i32;
    unsafe {
        let settings = gtk_settings_get_default();
        if !settings.is_null() {
            g_object_get(
                settings,
                c"gtk-double-click-time".as_ptr(),
                &mut ms as *mut i32,
                std::ptr::null::<c_char>(),
            );
        }
    }
    if ms > 0 {
        ms as u32
    } else {
        400
    }
}

#[cfg(target_os = "macos")]
pub fn double_click_ms() -> u32 {
    Command::new("/usr/bin/osascript")
        .args([
            "-l",
            "JavaScript",
            "-e",
            "ObjC.import('AppKit'); Math.round($.NSEvent.doubleClickInterval * 1000)",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| std::str::from_utf8(&o.stdout).ok()?.trim().parse().ok())
        .filter(|ms| *ms > 0)
        .unwrap_or(500)
}
