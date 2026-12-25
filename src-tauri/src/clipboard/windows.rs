use super::{malformed, too_large, validate, MAX_BYTES, MAX_PATHS};
use crate::disk::{display_path, err, Fault, R};
use std::{
    mem::{offset_of, size_of},
    path::{Component, Path, PathBuf, Prefix},
    ptr, slice, thread,
    time::Duration,
};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HGLOBAL},
    Globalization::{MultiByteToWideChar, CP_ACP, MB_ERR_INVALID_CHARS},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
            IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
        },
        Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT},
        Ole::{CF_HDROP, CF_UNICODETEXT},
    },
    UI::Shell::DROPFILES,
};

const HEADER: usize = size_of::<DROPFILES>();
const WIDE: usize = offset_of!(DROPFILES, fWide);

fn file_path(p: &Path) -> R<()> {
    if let Some(Component::Prefix(prefix)) = p.components().next() {
        if matches!(
            prefix.kind(),
            Prefix::Disk(_) | Prefix::UNC(..) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)
        ) {
            return Ok(());
        }
    }
    Err(malformed())
}

fn encode(paths: &[PathBuf], text: bool) -> R<Vec<u8>> {
    let mut bytes = Vec::new();
    if !text {
        bytes.resize(HEADER, 0);
        bytes[..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
        bytes[WIDE..WIDE + 4].copy_from_slice(&1u32.to_le_bytes());
    }
    for (i, path) in paths.iter().enumerate() {
        file_path(path)?;
        // The project root may come from canonicalize(), including verbatim UNC.
        let name = display_path(path.to_str().ok_or_else(malformed)?);
        if text && i != 0 {
            bytes.extend_from_slice(b"\r\0\n\0");
        }
        bytes.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        if !text {
            bytes.extend_from_slice(&[0, 0]);
        }
        if bytes.len() + 2 > MAX_BYTES {
            return Err(too_large());
        }
    }
    // One terminator for CF_UNICODETEXT, a second NUL after the last filename.
    bytes.extend_from_slice(&[0, 0]);
    Ok(bytes)
}

fn ansi_list(bytes: &[u8]) -> R<Vec<u16>> {
    // GlobalSize includes allocator padding. Do not decode beyond the list.
    let end = bytes
        .windows(2)
        .position(|w| w == [0, 0])
        .ok_or_else(malformed)?
        + 2;
    let mut words = vec![0; end];
    let n = unsafe {
        MultiByteToWideChar(
            CP_ACP,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            end as i32,
            words.as_mut_ptr(),
            end as i32,
        )
    };
    if n == 0 {
        return Err(malformed());
    }
    words.truncate(n as usize);
    Ok(words)
}

fn decode(bytes: &[u8]) -> R<Vec<PathBuf>> {
    if bytes.len() < HEADER {
        return Err(malformed());
    }
    if bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    let offset = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    let wide = bytes[WIDE..WIDE + 4] != [0; 4];
    if offset < HEADER || offset > bytes.len() || (wide && offset % 2 != 0) {
        return Err(malformed());
    }
    let data = &bytes[offset..];
    let words = if wide {
        data.chunks_exact(2)
            .map(|w| u16::from_le_bytes([w[0], w[1]]))
            .collect()
    } else {
        ansi_list(data)?
    };
    let mut paths = Vec::new();
    let mut rest = words.as_slice();
    loop {
        let end = rest.iter().position(|&w| w == 0).ok_or_else(malformed)?;
        if end == 0 {
            if paths.is_empty() {
                return Err(malformed());
            }
            validate(&paths)?;
            return Ok(paths);
        }
        if paths.len() == MAX_PATHS {
            return Err(too_large());
        }
        let path = PathBuf::from(String::from_utf16(&rest[..end]).map_err(|_| malformed())?);
        file_path(&path)?;
        paths.push(path);
        rest = &rest[end + 1..];
    }
}

struct Clipboard;

impl Clipboard {
    fn open(app: &AppHandle) -> R<Self> {
        let owner = app
            .get_webview_window("main")
            .and_then(|window| window.hwnd().ok())
            .map(|hwnd| hwnd.0)
            .filter(|hwnd| !hwnd.is_null())
            .ok_or_else(|| Fault("IO_ERROR", "无法获取主窗口，请重新打开 FileMind".into()))?;
        for delay in [0, 5, 10, 20, 40, 80] {
            if delay != 0 {
                thread::sleep(Duration::from_millis(delay));
            }
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self);
            }
        }
        err(
            "IO_ERROR",
            "无法打开系统剪贴板，可能正被其他程序占用，请稍后重试",
        )
    }

    fn sequence(&self) -> R<String> {
        match unsafe { GetClipboardSequenceNumber() } {
            0 => err("IO_ERROR", "无法确认剪贴板状态，请重新复制"),
            n => Ok(n.to_string()),
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

// Only a newly allocated block belongs to us. GetClipboardData returns a loan.
struct OwnedBlock(HGLOBAL);

impl Drop for OwnedBlock {
    fn drop(&mut self) {
        unsafe {
            GlobalFree(self.0);
        }
    }
}

impl OwnedBlock {
    fn new(bytes: &[u8]) -> R<Self> {
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) };
        if handle.is_null() {
            return err("IO_ERROR", "无法分配剪贴板内存，请分批复制");
        }
        let block = Self(handle);
        let dst = unsafe { GlobalLock(handle) };
        if dst.is_null() {
            return err("IO_ERROR", "无法写入剪贴板内存，请重试");
        }
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast(), bytes.len());
            GlobalUnlock(handle);
        }
        Ok(block)
    }
}

pub(super) fn write(app: &AppHandle, paths: &[PathBuf], text: bool) -> R<String> {
    let format = if text { CF_UNICODETEXT } else { CF_HDROP };
    // Finish all validation and allocation before replacing the selection.
    let block = OwnedBlock::new(&encode(paths, text)?)?;
    let clipboard = Clipboard::open(app)?;
    if unsafe { EmptyClipboard() } == 0 {
        return err("IO_ERROR", "无法更新系统剪贴板，请稍后重试");
    }
    if unsafe { SetClipboardData(format.into(), block.0) }.is_null() {
        return err("IO_ERROR", "写入系统剪贴板失败，请重新复制");
    }
    // SetClipboardData transferred ownership to Windows.
    std::mem::forget(block);
    // Closing first would allow another writer's sequence to authorize a move.
    clipboard.sequence()
}

fn external_data(_clipboard: &Clipboard) -> R<Option<Vec<u8>>> {
    if unsafe { IsClipboardFormatAvailable(CF_HDROP.into()) } == 0 {
        return Ok(None);
    }
    let handle = unsafe { GetClipboardData(CF_HDROP.into()) };
    if handle.is_null() {
        return err("IO_ERROR", "无法读取剪贴板中的文件，请重新复制");
    }
    let len = unsafe { GlobalSize(handle) };
    if len > MAX_BYTES {
        return Err(too_large());
    }
    let src = unsafe { GlobalLock(handle) };
    if src.is_null() {
        return err("IO_ERROR", "无法读取剪贴板内存，请重新复制");
    }
    // Copy within the lock. Never let a shell parser walk an unbounded HDROP.
    let bytes = unsafe { slice::from_raw_parts(src.cast::<u8>(), len) }.to_vec();
    unsafe {
        GlobalUnlock(handle);
    }
    Ok(Some(bytes))
}

fn read_selection(
    own: Option<&str>,
    sequence: &str,
    external: impl FnOnce() -> R<Option<Vec<u8>>>,
) -> R<(bool, Vec<PathBuf>)> {
    if own == Some(sequence) {
        return Ok((true, Vec::new()));
    }
    // Only CF_HDROP, even when the source also advertises Preferred DropEffect.
    let paths = match external()? {
        Some(bytes) => decode(&bytes)?,
        None => Vec::new(),
    };
    Ok((false, paths))
}

pub(super) fn read(app: &AppHandle, own: Option<&str>) -> R<(bool, Vec<PathBuf>)> {
    let clipboard = Clipboard::open(app)?;
    let sequence = clipboard.sequence()?;
    // Move the guard into the callback so the clipboard is closed before parsing.
    read_selection(own, &sequence, move || external_data(&clipboard))
}

#[cfg(test)]
mod tests;
