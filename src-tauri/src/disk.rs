use serde_json::{json, Value as V};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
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

pub type R<T> = Result<T, Fault>;
#[derive(Debug)]
pub struct Fault(pub &'static str, pub String);
impl Fault {
    pub fn json(&self) -> V {
        json!({"code":self.0,"message":self.1,"retryable":matches!(self.0,"FILE_IN_USE"|"RUNNING_APP"|"IO_ERROR"|"INDEX_BUSY"|"STALE_PLAN"|"DISK_FULL")})
    }
}
pub fn err<T>(code: &'static str, msg: &str) -> R<T> {
    Err(Fault(code, msg.into()))
}
pub fn invalid() -> Fault {
    Fault("INVALID_ARGUMENT", "参数无效，请检查输入".into())
}
impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Self {
        Self(
            match e.raw_os_error() {
                Some(32 | 33) => "FILE_IN_USE",
                Some(2 | 3) => "NOT_FOUND",
                Some(5) => "ACCESS_DENIED",
                Some(80 | 183) => "NAME_CONFLICT",
                Some(112) => "DISK_FULL",
                _ => "IO_ERROR",
            },
            e.to_string(),
        )
    }
}
impl From<rusqlite::Error> for Fault {
    fn from(e: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode::*;
        Self(
            match e.sqlite_error_code() {
                Some(DatabaseBusy | DatabaseLocked) => "INDEX_BUSY",
                Some(ConstraintViolation) => "NAME_CONFLICT",
                Some(CannotOpen) => {
                    return Self(
                        "IO_ERROR",
                        "无法打开索引或临时文件，请检查项目目录和应用数据目录的读写权限。".into(),
                    );
                }
                Some(ReadOnly | PermissionDenied) => {
                    return Self(
                        "ACCESS_DENIED",
                        "无法写入索引，请检查项目目录和索引文件的写入权限。".into(),
                    );
                }
                Some(DiskFull) => {
                    return Self("DISK_FULL", "索引写入失败，请检查磁盘剩余空间。".into())
                }
                Some(SystemIoFailure) => "IO_ERROR",
                _ => "INDEX_INVALID",
            },
            format!("索引操作失败：{e}"),
        )
    }
}
pub fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
pub fn field<'a>(d: &'a V, k: &str) -> R<&'a str> {
    d[k].as_str()
        .filter(|x| !x.trim().is_empty())
        .ok_or_else(invalid)
}
pub fn name(p: &Path) -> R<String> {
    p.file_name()
        .and_then(|v| v.to_str())
        .map(String::from)
        .ok_or_else(invalid)
}
// Office owner files disappear when the document closes. Match only known
// document formats, never arbitrary hidden files, ~$ notes or directories.
pub fn office_owner_name(name: &str) -> bool {
    if !name.starts_with("~$") {
        return false;
    }
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "doc"
            | "docx"
            | "docm"
            | "dot"
            | "dotx"
            | "dotm"
            | "xls"
            | "xlsx"
            | "xlsm"
            | "xlsb"
            | "xlt"
            | "xltx"
            | "xltm"
            | "ppt"
            | "pptx"
            | "pptm"
            | "pps"
            | "ppsx"
            | "ppsm"
            | "pot"
            | "potx"
            | "potm"
    )
}
pub fn office_owner_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(office_owner_name)
        && path.is_file()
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
pub fn kind(p: &Path) -> &'static str {
    entry_kind(p, p.is_dir())
}
pub fn entry_kind(p: &Path, directory: bool) -> &'static str {
    if directory {
        return "directory";
    }
    match p
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
        .as_str()
    {
        "txt" | "md" => "text",
        "url" => "url",
        "docx" => "docx",
        "xlsx" => "xlsx",
        "pptx" => "pptx",
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" => "image",
        _ => "file",
    }
}
pub fn unique(p: &Path, allow: bool) -> R<PathBuf> {
    if !p.try_exists()? {
        return Ok(p.into());
    }
    if !allow {
        return err("NAME_CONFLICT", "该名称已经存在，是否保留两者？");
    }
    let stem = p.file_stem().ok_or_else(invalid)?.to_string_lossy();
    let ext = p
        .extension()
        .map(|x| format!(".{}", x.to_string_lossy()))
        .unwrap_or_default();
    for i in 2..100000 {
        let q = p.with_file_name(format!("{stem} ({i}){ext}"));
        if !q.try_exists()? {
            return Ok(q);
        }
    }
    err("NAME_CONFLICT", "无法确定可用名称")
}
pub fn url(s: &str) -> R<String> {
    if s.chars().any(char::is_control) || s.len() > 8192 {
        return Err(invalid());
    }
    let u = url::Url::parse(s).map_err(|_| invalid())?;
    if !matches!(u.scheme(), "http" | "https") || u.host().is_none() {
        return err("INVALID_ARGUMENT", "请输入完整的 http 或 https 网址");
    }
    Ok(u.into())
}
pub fn bytes(c: &V) -> R<Vec<u8>> {
    match field(c, "kind")? {
        "url" => {
            Ok(format!("[InternetShortcut]\r\nURL={}\r\n", url(field(c, "url")?)?).into_bytes())
        }
        "text" => {
            let s = c["text"].as_str().ok_or_else(invalid)?;
            if s.len() > 2097152 {
                return err("UNSUPPORTED_CONTENT", "文件超过 2 MiB");
            }
            Ok(s.as_bytes().to_vec())
        }
        _ => Err(invalid()),
    }
}
pub fn draft_text(d: &V) -> R<Option<&str>> {
    let k = field(d, "kind")?;
    let Some(value) = d.get("text") else {
        return Ok(None);
    };
    if k != "text" {
        return Err(invalid());
    }
    let s = value.as_str().ok_or_else(invalid)?;
    if s.len() > 2097152 {
        return err("UNSUPPORTED_CONTENT", "文件超过 2 MiB");
    }
    Ok(Some(s))
}
pub fn create(path: &Path, d: &V) -> R<()> {
    let k = field(d, "kind")?;
    let text = draft_text(d)?;
    if k == "directory" {
        fs::create_dir(path)?;
        return Ok(());
    }
    let data = match k {
        "url" => bytes(d)?,
        "text" => text.unwrap_or("").as_bytes().to_vec(),
        "docx" => include_bytes!("../templates/empty.docx").to_vec(),
        "xlsx" => include_bytes!("../templates/empty.xlsx").to_vec(),
        "pptx" => include_bytes!("../templates/empty.pptx").to_vec(),
        _ => return Err(invalid()),
    };
    let mut f = File::create_new(path)?;
    f.write_all(&data)?;
    f.sync_all()?;
    Ok(())
}
fn decode(p: &Path, data: &[u8], file_key: String) -> R<(V, bool, bool)> {
    use std::hash::{DefaultHasher, Hasher};
    let k = kind(p);
    if !matches!(k, "text" | "url") {
        return err("UNSUPPORTED_CONTENT", "请用系统应用打开");
    }
    if data.len() > 2097152 {
        return err("UNSUPPORTED_CONTENT", "文件超过 2 MiB");
    }
    let mut hash = DefaultHasher::new();
    hash.write(data);
    let raw = std::str::from_utf8(data)
        .map_err(|_| Fault("UNSUPPORTED_CONTENT", "只支持 UTF-8 文件".into()))?;
    let text = raw.trim_start_matches('\u{feff}');
    let content = if k == "url" {
        let link = text
            .lines()
            .find_map(|x| x.strip_prefix("URL="))
            .ok_or_else(invalid)?;
        json!({"kind":"url","url":url(link)?})
    } else {
        json!({"kind":"text","text":text})
    };
    Ok((
        json!({"content":content,"contentVersion":format!("{}-{:x}",file_key,hash.finish())}),
        raw != text,
        raw.contains("\r\n"),
    ))
}
pub fn read(p: &Path) -> R<(V, bool, bool)> {
    if !matches!(kind(p), "text" | "url") {
        return err("UNSUPPORTED_CONTENT", "请用系统应用打开");
    }
    let file = File::options().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(p)?;
    let file_key = opened_key(&file)?;
    let mut data = Vec::new();
    file.take(2097153).read_to_end(&mut data)?;
    decode(p, &data, file_key)
}
fn save_repair(detail: &str, error: Fault) -> Fault {
    Fault(
        "REPAIR_REQUIRED",
        format!("内容已保存到磁盘，但{detail}，请重新核对该文件，已保留当前草稿。原因：{}", error.1),
    )
}
pub struct Saved {
    pub value: V,
    pub file_key: String,
}
#[cfg(test)]
thread_local! {
    static FAIL_SAVE_READBACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static AFTER_SAVE_PERSIST: std::cell::RefCell<Option<Box<dyn FnOnce(&Path)>>> = std::cell::RefCell::new(None);
}
#[cfg(test)]
pub fn fail_next_save_readback() {
    FAIL_SAVE_READBACK.with(|flag| flag.set(true));
}
#[cfg(test)]
pub fn after_next_save_persist(hook: impl FnOnce(&Path) + 'static) {
    AFTER_SAVE_PERSIST.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}
pub fn save(p: &Path, d: &V) -> R<Saved> {
    let (old, bom, crlf) = read(p)?;
    if d["contentVersion"] != old["contentVersion"] {
        return err("CONTENT_CHANGED", "文件已在外部修改，已保留当前草稿");
    }
    let mut c = d["content"].clone();
    if c["kind"] != old["content"]["kind"] {
        return Err(invalid());
    }
    if crlf && kind(p) == "text" {
        c["text"] = json!(c["text"]
            .as_str()
            .ok_or_else(invalid)?
            .replace("\r\n", "\n")
            .replace('\n', "\r\n"))
    }
    let mut data = if bom { vec![239, 187, 191] } else { Vec::new() };
    data.extend(bytes(&c)?);
    let mut t = tempfile::NamedTempFile::new_in(p.parent().ok_or_else(invalid)?)?;
    t.write_all(&data)?;
    t.as_file().sync_all()?;
    if t.as_file().metadata()?.len() > 2097152 {
        return err("UNSUPPORTED_CONTENT", "文件超过 2 MiB");
    }
    if read(p)?.0 != old {
        return err("CONTENT_CHANGED", "保存前文件已改变");
    }
    let file = t.persist(p).map_err(|e| e.error)?;
    #[cfg(test)]
    if let Some(hook) = AFTER_SAVE_PERSIST.with(|slot| slot.borrow_mut().take()) {
        hook(p);
    }
    let file_key = opened_key(&file).map_err(|e| save_repair("无法确认文件身份", e))?;
    let expected = decode(p, &data, file_key.clone())
        .map_err(|e| save_repair("无法生成保存结果", e))?
        .0;
    #[cfg(test)]
    if FAIL_SAVE_READBACK.with(|flag| flag.replace(false)) {
        return Err(save_repair(
            "保存后回读失败",
            Fault("IO_ERROR", "测试注入的保存后回读失败".into()),
        ));
    }
    // Compare the path's current identity and content with the exact bytes
    // and handle that were published, including BOM and newline conversion.
    let (value, _, _) = read(p)
        .map_err(|e| save_repair("保存后回读失败", e))?;
    if value != expected {
        return err(
            "REPAIR_REQUIRED",
            "本次内容已写入磁盘，但文件随后被外部替换或改写，请重新核对该文件，已保留当前草稿",
        );
    }
    Ok(Saved { value, file_key })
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
