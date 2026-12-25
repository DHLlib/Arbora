//! Only transport real paths. The service owns node validation, the project
//! session and any pending move. Never interpret an external cut as a move.
use crate::disk::{err, Fault, R};
use std::path::PathBuf;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as native;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as native;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_PATHS: usize = 16_384;

fn malformed() -> Fault {
    Fault(
        "UNSUPPORTED_CONTENT",
        "剪贴板中的文件列表无效，请重新复制文件".into(),
    )
}

fn too_large() -> Fault {
    Fault(
        "UNSUPPORTED_CONTENT",
        "剪贴板中的文件列表过大，请分批复制".into(),
    )
}

fn validate(paths: &[PathBuf]) -> R<()> {
    if paths.is_empty() {
        return err("INVALID_ARGUMENT", "请先选择要复制的文件或文件夹");
    }
    if paths.len() > MAX_PATHS {
        return Err(too_large());
    }
    let mut size = 0;
    for path in paths {
        let name = path.to_str().ok_or_else(malformed)?;
        if !path.is_absolute() || name.chars().any(char::is_control) {
            return Err(malformed());
        }
        size += name.len() + 1;
        if size > MAX_BYTES {
            return Err(too_large());
        }
    }
    Ok(())
}

pub fn write(app: &tauri::AppHandle, paths: &[PathBuf], text: bool) -> R<String> {
    validate(paths)?;
    native::write(app, paths, text)
}

/// Pass only the last successful file write token for the active session.
/// An empty external result means the current selection contains no files.
pub fn read(app: &tauri::AppHandle, own: Option<&str>) -> R<(bool, Vec<PathBuf>)> {
    if own == Some("local") {
        return Ok((true, Vec::new()));
    }
    native::read(app, own)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_empty_relative_and_injected_names_before_writing() {
        let root = if cfg!(windows) { r"C:\files" } else { "/files" };
        let path = PathBuf::from(root);
        assert!(validate(&[]).is_err());
        assert!(validate(&[PathBuf::from("relative")]).is_err());
        for bad in ["", "a\0b", "a\nb", "a\rb"] {
            let item = if bad.is_empty() {
                PathBuf::new()
            } else {
                path.join(bad)
            };
            assert!(validate(&[path.clone(), item]).is_err());
        }
        assert!(validate(&vec![path; MAX_PATHS + 1]).is_err());
    }
}
