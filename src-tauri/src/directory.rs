//! Directory enumeration. Keep file keys compatible with disk::key.
use crate::disk::*;
use std::{fs, path::Path};
#[cfg(windows)]
use crate::platform::handle_key;
#[cfg(windows)]
use std::{
    fs::File,
    io,
    mem::{offset_of, size_of},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::PathBuf,
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::*;

pub struct Entry {
    pub name: String,
    pub key: String,
    pub directory: bool,
}
#[derive(Default)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub incomplete: bool,
}

impl Listing {
    fn eligible(&mut self, name: &str, directory: bool) -> bool {
        if internal_name(name) || (!directory && office_owner_name(name)) {
            return false;
        }
        if safe(name).is_err() {
            self.incomplete = true;
            return false;
        }
        true
    }

    #[cfg(windows)]
    fn accept(&mut self, path: &Path, name: String, attrs: u32, identity: Option<String>) {
        let directory = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
        if !self.eligible(&name, directory) {
            return;
        }
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            self.incomplete = true;
            return;
        }
        if let Some(key) = identity.or_else(|| key(&path.join(&name)).ok()) {
            self.entries.push(Entry {
                name,
                key,
                directory,
            });
        } else {
            self.incomplete = true;
        }
    }

    #[cfg(windows)]
    fn fallback(path: &Path) -> R<Self> {
        use std::os::windows::fs::MetadataExt;
        let mut out = Self::default();
        for file in fs::read_dir(path)? {
            let file = file?;
            match (file.file_name().into_string(), file.metadata()) {
                (Ok(n), Ok(m)) => out.accept(path, n, m.file_attributes(), None),
                _ => out.incomplete = true,
            }
        }
        Ok(out)
    }
}

// One aligned buffer per scan, reused for every directory.
#[cfg(windows)]
pub struct Reader(Vec<u64>);
#[cfg(windows)]
impl Default for Reader {
    fn default() -> Self {
        Self(vec![0; 8192])
    }
}

#[cfg(windows)]
impl Reader {
    pub fn list(&mut self, root: &Path, path: &Path, expected: &str) -> R<Listing> {
        let dir = File::options()
            .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let handle = dir.as_raw_handle();
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return err("UNSAFE_LINK", "不能扫描目录联接");
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 || handle_key(&info) != expected {
            return err("SOURCE_CHANGED", "扫描期间目录已变化，请重新核对");
        }
        // Verify the opened handle, including any ancestor replaced since enumeration.
        let mut resolved = [0u16; 512];
        let len = unsafe {
            GetFinalPathNameByHandleW(handle, resolved.as_mut_ptr(), resolved.len() as u32, 0)
        } as usize;
        if len == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let actual = if len < resolved.len() {
            use std::os::windows::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_wide(&resolved[..len]))
        } else {
            fs::canonicalize(path)?
        };
        if !actual.starts_with(root) || actual != path {
            return err("OUTSIDE_ROOT", "扫描目录路径已改变");
        }

        let capacity = self.0.len() * size_of::<u64>();
        let mut out = Listing::default();
        let mut class = FileIdBothDirectoryRestartInfo;
        loop {
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    handle,
                    class,
                    self.0.as_mut_ptr().cast(),
                    capacity as u32,
                )
            };
            if ok == 0 {
                let error = io::Error::last_os_error();
                return match error.raw_os_error() {
                    Some(18) => Ok(out), // ERROR_NO_MORE_FILES
                    Some(1 | 50 | 87) => Listing::fallback(path),
                    _ => Err(error.into()),
                };
            }
            class = FileIdBothDirectoryInfo;
            let mut offset = 0;
            loop {
                if offset % 8 != 0 || offset + size_of::<FILE_ID_BOTH_DIR_INFO>() > capacity {
                    return err("IO_ERROR", "目录记录偏移无效");
                }
                // The kernel writes aligned variable-length records. Check the fixed
                // header and trailing UTF-16 range separately before reading either.
                let ptr = unsafe { self.0.as_ptr().cast::<u8>().add(offset) };
                let record = unsafe { &*ptr.cast::<FILE_ID_BOTH_DIR_INFO>() };
                let next = record.NextEntryOffset as usize;
                let name_offset = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                let bytes = record.FileNameLength as usize;
                if bytes % 2 != 0
                    || offset + name_offset + bytes > capacity
                    || (next != 0 && next < name_offset + bytes)
                {
                    return err("IO_ERROR", "目录记录长度无效");
                }
                let wide = unsafe {
                    std::slice::from_raw_parts(ptr.add(name_offset).cast::<u16>(), bytes / 2)
                };
                match String::from_utf16(wide) {
                    Ok(n) if n != "." && n != ".." => {
                        let k = (record.FileId != 0).then(|| {
                            format!(
                                "{:x}-{:016x}-{:x}",
                                info.dwVolumeSerialNumber,
                                record.FileId as u64,
                                record.CreationTime as u64
                            )
                        });
                        out.accept(path, n, record.FileAttributes, k);
                    }
                    Err(_) => out.incomplete = true,
                    _ => {}
                }
                if next == 0 {
                    break;
                }
                offset += next;
            }
        }
    }
}

#[cfg(unix)]
#[derive(Default)]
pub struct Reader;

#[cfg(unix)]
impl Reader {
    pub fn list(&mut self, root: &Path, path: &Path, expected: &str) -> R<Listing> {
        let dir = crate::platform::open_directory(path)?;
        let check = || -> R<()> {
            if !path.starts_with(root) || fs::canonicalize(path)? != path {
                return err("OUTSIDE_ROOT", "扫描目录路径已改变");
            }
            if opened_key(&dir)? != expected || key(path)? != expected {
                return err("SOURCE_CHANGED", "扫描期间目录已变化，请重新核对");
            }
            Ok(())
        };
        check()?;
        let mut out = Listing::default();
        for item in fs::read_dir(path)? {
            let Ok(item) = item else {
                out.incomplete = true;
                continue;
            };
            let Ok(name) = item.file_name().into_string() else {
                out.incomplete = true;
                continue;
            };
            if internal_name(&name) {
                continue;
            }
            let Ok(meta) = normal(&item.path()) else {
                out.incomplete = true;
                continue;
            };
            let directory = meta.is_dir();
            if out.eligible(&name, directory) {
                out.entries.push(Entry {
                    name, directory, key: crate::platform::metadata_key(&meta),
                });
            }
        }
        check()?;
        Ok(out)
    }
}

// Cross-platform copies retain v1 names and IDs. Both kinds of sibling slot
// must change in one transaction, including lazy or currently missing entries.
pub(crate) fn rekey_names(tx: &rusqlite::Transaction<'_>) -> R<()> {
    let mut select = tx.prepare(
        "SELECT rowid,name,container FROM nodes WHERE parent_id IS NOT NULL ORDER BY rowid",
    )?;
    let mut update = tx.prepare("UPDATE nodes SET name_key=?,container_key=? WHERE rowid=?")?;
    let mut rows = select.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        let container: Option<String> = row.get(2)?;
        let result = update.execute(rusqlite::params![
            name_key(&name), container.as_deref().map(name_key), row.get::<_, i64>(0)?
        ]);
        if let Err(e) = result {
            if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                return err("NAME_CONFLICT", "项目中的名称在当前平台发生冲突，已保留原名称和关联");
            }
            return Err(e.into());
        }
    }
    Ok(())
}
