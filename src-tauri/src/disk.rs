use serde_json::{json, Value as V};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
pub(crate) use crate::platform::{
    identity_handle, key, normal, opened_key, recycle, reject_running, safe, shell_path,
};

pub(crate) fn open_index_file(path: &Path, flags: rusqlite::OpenFlags) -> R<rusqlite::Connection> {
    if !normal(path)?.is_file() {
        return err("INDEX_INVALID", "索引必须是普通文件");
    }
    #[cfg(windows)]
    let db = rusqlite::Connection::open_with_flags(path, flags)?;
    #[cfg(unix)]
    let db = {
        // Resolve aliases such as /var on macOS, but never follow the index
        // itself. Recheck the entry before allowing any migration or scan.
        let expected = key(path)?;
        let parent = fs::canonicalize(path.parent().ok_or_else(invalid)?)?;
        let db = rusqlite::Connection::open_with_flags(
            parent.join(path.file_name().ok_or_else(invalid)?),
            flags | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        if key(path)? != expected {
            return err("SOURCE_CHANGED", "打开时项目索引已更换");
        }
        db
    };
    // SQLite can silently retry a requested read/write open as read-only.
    // A live session must be writable before running any migration or scan.
    if flags.contains(rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        && db.is_readonly(rusqlite::MAIN_DB)?
    {
        return err("ACCESS_DENIED", "索引仅可读取，请检查项目目录和索引的写入权限。");
    }
    Ok(db)
}

pub type R<T> = Result<T, Fault>;
#[derive(Debug)]
pub struct Fault(pub &'static str, pub String);

pub(crate) fn display_path(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }
}

/// Add the failing step to OS errors without losing the IPC error code.
pub(crate) fn path_error<'a, E: Into<Fault>>(
    action: &'static str,
    path: &'a Path,
) -> impl FnOnce(E) -> Fault + 'a {
    move |error| {
        let Fault(code, message) = error.into();
        if !matches!(code, "ACCESS_DENIED" | "FILE_IN_USE" | "IO_ERROR" | "NOT_FOUND") {
            return Fault(code, message);
        }
        let path = display_path(&path.to_string_lossy());
        Fault(code, format!("无法{action}「{path}」。{message}"))
    }
}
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
            #[cfg(windows)]
            match e.raw_os_error() {
                Some(32 | 33) => "FILE_IN_USE",
                Some(2 | 3) => "NOT_FOUND",
                Some(5) => "ACCESS_DENIED",
                Some(80 | 183) => "NAME_CONFLICT",
                Some(112) => "DISK_FULL",
                _ => "IO_ERROR",
            },
            #[cfg(unix)]
            match e.raw_os_error() {
                Some(libc::ENOENT | libc::ENOTDIR) => "NOT_FOUND",
                Some(libc::EACCES | libc::EPERM | libc::EROFS) => "ACCESS_DENIED",
                Some(libc::EEXIST | libc::ENOTEMPTY) => "NAME_CONFLICT",
                Some(libc::EBUSY | libc::ETXTBSY) => "FILE_IN_USE",
                Some(libc::ENOSPC | libc::EDQUOT) => "DISK_FULL",
                Some(libc::ELOOP) => "UNSAFE_LINK",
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
pub(crate) fn name_key(value: &str) -> String {
    #[cfg(windows)]
    { value.to_uppercase() }
    #[cfg(unix)]
    { value.to_owned() }
}

// Reserve the namespace for writes, but suppress only known artifacts on reads.
// In particular, an unsupported .filemind-notes must leave a coverage warning.
pub(crate) fn internal_name(value: &str) -> bool {
    if !value.get(..9).is_some_and(|s| s.eq_ignore_ascii_case(".filemind")) {
        return false;
    }
    #[cfg(windows)]
    let folded = value.to_ascii_lowercase();
    #[cfg(windows)]
    let value = folded.as_str();
    matches!(value, ".filemind" | ".filemind-journal" | ".filemind-wal" | ".filemind-shm"
        | ".filemind.json" | ".filemind-recycle")
        || value.strip_prefix(".filemind-stage-").is_some_and(|s| {
            s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric())
        })
        || value.strip_prefix(".filemind-trash-").is_some_and(|s| {
            s.len() == 36 && uuid::Uuid::parse_str(s).is_ok()
        })
}
pub fn kind(p: &Path) -> &'static str {
    entry_kind(p, p.is_dir())
}
fn text_extension(format: &str) -> Option<&'static str> {
    match format {
        "txt" => Some(".txt"),
        "md" => Some(".md"),
        "csv" => Some(".csv"),
        "json" => Some(".json"),
        _ => None,
    }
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
        ext if text_extension(ext).is_some() => "text",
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
const TEXT_LIMIT: usize = 2 * 1024 * 1024;
fn checked_text(value: &V) -> R<&str> {
    let s = value.as_str().ok_or_else(invalid)?;
    if s.len() > TEXT_LIMIT {
        return err("UNSUPPORTED_CONTENT", "文件超过 2 MiB");
    }
    Ok(s)
}
pub fn bytes(c: &V) -> R<Vec<u8>> {
    match field(c, "kind")? {
        "url" => {
            Ok(format!("[InternetShortcut]\r\nURL={}\r\n", url(field(c, "url")?)?).into_bytes())
        }
        "text" => Ok(checked_text(&c["text"])?.as_bytes().to_vec()),
        _ => Err(invalid()),
    }
}
// Validate the same draft at preview and at staging, where the temporary
// filename has no extension. Only a text draft can supply a format or body.
pub fn draft_fields(d: &V) -> R<(&'static str, &str)> {
    let k = field(d, "kind")?;
    if k == "text" {
        let format = match d.get("format") {
            None => "txt",
            Some(value) => value.as_str().ok_or_else(invalid)?,
        };
        let ext = text_extension(format).ok_or_else(invalid)?;
        let text = d.get("text").map(checked_text).transpose()?.unwrap_or("");
        return Ok((ext, text));
    }
    if d.get("text").is_some() || d.get("format").is_some() {
        return Err(invalid());
    }
    let ext = match k {
        "directory" => "",
        "url" => ".url",
        "docx" => ".docx",
        "xlsx" => ".xlsx",
        "pptx" => ".pptx",
        _ => return Err(invalid()),
    };
    Ok((ext, ""))
}
pub fn create(path: &Path, d: &V) -> R<()> {
    let k = field(d, "kind")?;
    let (_, text) = draft_fields(d)?;
    if k == "directory" {
        fs::create_dir(path)?;
        return Ok(());
    }
    let data = match k {
        "url" => bytes(d)?,
        "text" => text.as_bytes().to_vec(),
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
    if data.len() > TEXT_LIMIT {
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
    let file = crate::platform::open_read(p)?;
    let file_key = opened_key(&file)?;
    let mut data = Vec::new();
    file.take(TEXT_LIMIT as u64 + 1).read_to_end(&mut data)?;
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
    // The original BOM and CRLF conversion count towards the on-disk limit.
    if data.len() > TEXT_LIMIT {
        return err("UNSUPPORTED_CONTENT", "文件超过 2 MiB");
    }
    let mut t = tempfile::NamedTempFile::new_in(p.parent().ok_or_else(invalid)?)?;
    t.write_all(&data)?;
    t.as_file().sync_all()?;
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
