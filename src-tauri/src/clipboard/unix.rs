use super::{malformed, too_large, validate, MAX_BYTES, MAX_PATHS};
use crate::disk::{err, R};
use std::path::PathBuf;
use tauri::AppHandle;
use url::Url;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as desktop;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as desktop;

pub(super) fn write(app: &AppHandle, paths: &[PathBuf], text: bool) -> R<String> {
    match desktop::write(app, paths, text) {
        Ok(token) => Ok(token),
        // Only file selections have a session-local representation. A copied
        // path must be pasteable in another app to count as a successful write.
        Err(e) if !text && e.0 == "IO_ERROR" => Ok("local".into()),
        Err(e) => Err(e),
    }
}

pub(super) fn read(app: &AppHandle, own: Option<&str>) -> R<(bool, Vec<PathBuf>)> {
    desktop::read(app, own)
}

fn local_files<'a>(uris: impl Iterator<Item = &'a str>) -> R<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for uri in uris {
        if paths.len() == MAX_PATHS {
            return Err(too_large());
        }
        // URL parsing otherwise normalizes relative file: names and control
        // characters, which could silently select a different local file.
        if !uri.starts_with("file:/")
            || uri.chars().any(char::is_control)
            || uri.contains('\\')
            || uri.contains("%2F")
            || uri.contains("%2f")
        {
            return Err(malformed());
        }
        let url = Url::parse(uri).map_err(|_| malformed())?;
        if url.scheme() != "file"
            || url.host_str().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return err("UNSUPPORTED_CONTENT", "只能粘贴本机文件或文件夹");
        }
        paths.push(url.to_file_path().map_err(|_| malformed())?);
    }
    if !paths.is_empty() {
        validate(&paths)?;
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_uris_keep_spaces_and_literal_percent_signs() {
        assert_eq!(
            local_files(["file:///tmp/%E6%96%87%20%23%25"].into_iter()).unwrap(),
            [PathBuf::from("/tmp/文 #%")]
        );
        for bad in [
            "file:relative",
            "file:///tmp/%2fname",
            "file://server/docs",
            "https://example.org/a",
            "file:///tmp/%00name",
            "file:///tmp/%FF",
        ] {
            assert!(local_files(["file:///tmp/a", bad].into_iter()).is_err());
        }
    }
}
