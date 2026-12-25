use super::{local_files, malformed, too_large, MAX_BYTES};
use crate::disk::{Fault, R};
use gtk::{gdk, Clipboard, TargetEntry, TargetFlags};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};
use tauri::AppHandle;
use url::Url;

const URIS: &str = "text/uri-list";
const GNOME: &str = "x-special/gnome-copied-files";

// GTK has no cross-backend sequence number. Only GTK's live data provider
// holds the strong reference. Losing ownership invalidates the token even
// when a clipboard manager subsequently offers identical paths.
thread_local! {
    static OWNER: RefCell<Weak<String>> = RefCell::new(Weak::new());
}

fn unavailable() -> Fault {
    Fault(
        "IO_ERROR",
        "无法访问桌面剪贴板，请检查桌面会话后重试".into(),
    )
}

fn on_main<T: Send + 'static>(
    app: &AppHandle,
    task: impl FnOnce(Clipboard) -> R<T> + Send + 'static,
) -> R<T> {
    let run = move || {
        let display = gdk::Display::default().ok_or_else(unavailable)?;
        task(Clipboard::default(&display).ok_or_else(unavailable)?)
    };
    if gtk::is_initialized_main_thread() {
        return run();
    }
    // The service may hold the project lock. Cancel a queued task if GTK is
    // waiting on that lock, without publishing a late write after fallback.
    let pending = Arc::new(AtomicBool::new(true));
    let queued = pending.clone();
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        if queued.swap(false, Ordering::AcqRel) {
            let _ = tx.send(run());
        }
    })
    .map_err(|_| unavailable())?;
    match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(result) => result,
        Err(_) if pending.swap(false, Ordering::AcqRel) => Err(unavailable()),
        Err(_) => rx.recv().map_err(|_| unavailable())?,
    }
}

pub(super) fn write(app: &AppHandle, paths: &[PathBuf], text: bool) -> R<String> {
    let (types, data) = if text {
        let lines = paths
            .iter()
            .map(|p| p.to_str().ok_or_else(malformed))
            .collect::<R<Vec<_>>>()?;
        (
            ["UTF8_STRING", "text/plain;charset=utf-8", "text/plain"].as_slice(),
            vec![lines.join("\n")],
        )
    } else {
        let uris = paths
            .iter()
            .map(|p| {
                Url::from_file_path(p)
                    .map(String::from)
                    .map_err(|_| malformed())
            })
            .collect::<R<Vec<_>>>()?;
        (
            [URIS, GNOME].as_slice(),
            vec![
                format!("{}\r\n", uris.join("\r\n")),
                format!("copy\n{}", uris.join("\n")),
            ],
        )
    };
    if data.iter().any(|s| s.len() > MAX_BYTES) {
        return Err(too_large());
    }
    on_main(app, move |clipboard| {
        let token = Rc::new(uuid::Uuid::now_v7().as_u128().to_string());
        let provider = token.clone();
        let targets: Vec<_> = types
            .iter()
            .enumerate()
            .map(|(i, name)| {
                TargetEntry::new(name, TargetFlags::empty(), if text { 0 } else { i as u32 })
            })
            .collect();
        if !clipboard.set_with_data(&targets, move |_, selection, index| {
            let _keep_alive = &provider;
            selection.set(&selection.target(), 8, data[index as usize].as_bytes());
        }) {
            return Err(unavailable());
        }
        OWNER.with(|owner| owner.replace(Rc::downgrade(&token)));
        Ok((*token).clone())
    })
}

fn parse(data: &[u8], gnome: bool) -> R<Vec<PathBuf>> {
    let text = std::str::from_utf8(data).map_err(|_| malformed())?;
    let mut lines = text.strip_suffix('\0').unwrap_or(text).lines();
    if gnome && !matches!(lines.next(), Some("copy" | "cut")) {
        return Err(malformed());
    }
    local_files(lines.filter(|s| !s.is_empty() && !s.starts_with('#')))
}

pub(super) fn read(app: &AppHandle, own: Option<&str>) -> R<(bool, Vec<PathBuf>)> {
    let own = own.map(str::to_owned);
    on_main(app, move |clipboard| {
        for target in [URIS, GNOME] {
            let selection = clipboard.wait_for_contents(&gdk::Atom::intern(target));
            if let Some(token) = OWNER.with(|owner| owner.borrow().upgrade()) {
                if own.as_deref() == Some(token.as_str()) {
                    return Ok((true, Vec::new()));
                }
            }
            if let Some(data) = selection {
                if data.length() <= 0 || data.format() != 8 {
                    return Err(malformed());
                }
                if data.length() as usize > MAX_BYTES {
                    return Err(too_large());
                }
                return Ok((false, parse(&data.data(), target == GNOME)?));
            }
        }
        Ok((false, Vec::new()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnome_cut_and_uri_list_both_only_return_paths() {
        let paths = [PathBuf::from("/tmp/a b")];
        assert_eq!(parse(b"cut\nfile:///tmp/a%20b\n", true).unwrap(), paths);
        assert_eq!(
            parse(b"#comment\r\nfile:///tmp/a%20b\r\n", false).unwrap(),
            paths
        );
        assert!(parse(b"move\nfile:///tmp/a", true).is_err());
    }
}
