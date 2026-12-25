//! Explorer hands a native folder to the process, never to the WebView.
//! The existing Project lock remains the sole authority for opening a writer.
use crate::{disk::*, project::Project, scan::Scan};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

#[cfg(windows)]
mod pipe;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(crate) struct Request {
    pub root: PathBuf,
    pub bind: bool,
    identity: String,
    relative: PathBuf,
}

// Consumed once even if the WebView reloads or the first open fails.
static STARTUP: Mutex<Option<R<Request>>> = Mutex::new(None);

pub(crate) fn forward() -> bool {
    #[cfg(windows)]
    {
        let request = parse(std::env::args_os().skip(1));
        if let Some(Ok(req)) = &request {
            if !req.bind && pipe::send(&req.identity, &req.relative) {
                return true;
            }
        }
        *STARTUP.lock().unwrap() = request;
    }
    false
}

#[cfg(any(windows, test))]
fn parse(mut args: impl Iterator<Item = std::ffi::OsString>) -> Option<R<Request>> {
    if args.next()? != "--open-folder" {
        return None;
    }
    let Some(path) = args.next().filter(|_| args.next().is_none()) else {
        return Some(err("INVALID_ARGUMENT", "请从资源管理器选择一个文件夹"));
    };
    // Explorer may substitute a drive root in "%1". The final backslash
    // then escapes the closing quote in the Windows argv parser.
    #[cfg(windows)]
    let path = match path.to_str().map(str::as_bytes) {
        Some([drive, b':', b'"']) if drive.is_ascii_alphabetic() => {
            std::ffi::OsString::from(format!("{}:\\", *drive as char))
        }
        _ => path,
    };
    Some(resolve(Path::new(&path)))
}

fn validate(path: &Path) -> R<()> {
    if !path.is_absolute() || path.to_str().is_none() {
        return err("INVALID_ARGUMENT", "请选择使用绝对路径的文件夹");
    }
    for part in path.components() {
        match part {
            Component::RootDir => {}
            #[cfg(windows)]
            Component::Prefix(prefix) => {
                use std::path::Prefix::*;
                match prefix.kind() {
                    Disk(_) | VerbatimDisk(_) => {}
                    UNC(server, share) | VerbatimUNC(server, share) => {
                        safe(server.to_str().ok_or_else(invalid)?)?;
                        safe(share.to_str().ok_or_else(invalid)?)?;
                        if share.eq_ignore_ascii_case("pipe") {
                            return Err(invalid());
                        }
                    }
                    _ => return Err(invalid()),
                }
            }
            Component::Normal(name) => safe(name.to_str().ok_or_else(invalid)?)?,
            _ => return err("INVALID_ARGUMENT", "目录路径不能包含上级引用"),
        }
    }
    // Check every component before canonicalization can erase a junction.
    for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if !normal(dir).map_err(path_error("检查目录", dir))?.is_dir() {
            return err("INVALID_ARGUMENT", "请选择文件夹，不能直接打开文件");
        }
    }
    Ok(())
}

fn marker(dir: &Path, name: &str) -> R<bool> {
    let path = dir.join(name);
    match normal(&path) {
        Ok(m) if m.is_file() => Ok(true),
        Ok(_) => err("INDEX_INVALID", "项目索引不是普通文件，已停止打开"),
        Err(Fault("NOT_FOUND", _)) => Ok(false),
        Err(e) => Err(path_error("检查项目索引", &path)(e)),
    }
}

fn resolve(path: &Path) -> R<Request> {
    validate(path)?;
    let folder = fs::canonicalize(path).map_err(path_error("解析目录", path))?;
    // Long names resolved from short aliases must obey the same rules.
    if folder != path {
        validate(&folder)?;
    }
    let mut legacy = false;
    for root in folder.ancestors() {
        if marker(root, ".filemind")? {
            return Ok(Request {
                root: root.to_owned(),
                bind: false,
                identity: key(root)?,
                relative: folder.strip_prefix(root).unwrap().to_owned(),
            });
        }
        legacy |= marker(root, ".filemind.json")?;
    }
    if legacy {
        return err("INDEX_INVALID", "此目录或上级目录中有旧索引，未创建新项目");
    }
    Ok(Request {
        identity: key(&folder)?,
        root: folder,
        bind: true,
        relative: PathBuf::new(),
    })
}

#[derive(Default)]
pub(crate) struct Inbox {
    #[cfg(windows)]
    listener: Option<Arc<Mutex<Option<pipe::Listener>>>>,
    pending: Arc<Mutex<Option<PathBuf>>>,
}

impl Inbox {
    pub fn close(&mut self) {
        #[cfg(windows)]
        if let Some(slot) = &self.listener {
            slot.lock().unwrap().take();
        }
        self.pending = Arc::default();
    }

    pub fn listen(&mut self, _app: &tauri::AppHandle, _p: &Project) {
        self.close();
        #[cfg(windows)]
        {
            use tauri::{Emitter, Manager, WindowEvent};
            let app = _app.clone();
            let Some(window) = app.get_webview_window("main") else {
                return;
            };
            // Install once per window. Closing the window directly bypasses
            // project_close, so break the worker -> AppHandle cycle here too.
            let slot = self.listener.get_or_insert_with(|| {
                let slot = Arc::new(Mutex::new(None));
                let weak = Arc::downgrade(&slot);
                window.on_window_event(move |event| {
                    if let WindowEvent::Destroyed = event {
                        if let Some(slot) = weak.upgrade() {
                            slot.lock().unwrap().take();
                        }
                    }
                });
                slot
            });
            let pending = self.pending.clone();
            let start = || -> R<pipe::Listener> {
                Ok(pipe::Listener::new(&key(&_p.root)?, move |relative| {
                    // Bursts of Explorer requests only need the latest focus.
                    *pending.lock().unwrap() = Some(relative);
                    let session = Arc::downgrade(&pending);
                    let handle = app.clone();
                    app.run_on_main_thread(move || {
                        if session.upgrade().is_none() {
                            return;
                        }
                        if let Some(window) = handle.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                            let _ = handle.emit_to(
                                "main",
                                "fm:launch",
                                json!({"apiVersion":1,"data":{}}),
                            );
                        }
                    })
                    .is_ok()
                })?)
            };
            // A broken notification channel must not invalidate a live project.
            match start() {
                Ok(listener) => *slot.lock().unwrap() = Some(listener),
                Err(e) => eprintln!("无法监听目录定位请求：{}", e.1),
            }
        }
    }

    pub fn take(&mut self, current: Option<&Project>) -> R<Option<Request>> {
        if let Some(start) = STARTUP.lock().unwrap().take() {
            let now = start?.recheck()?;
            if current.is_some_and(|p| p.root != now.root) {
                return err("INDEX_BUSY", "另一个项目已经打开，请重新选择目录");
            }
            return Ok(Some(now));
        }
        let Some(relative) = self.pending.lock().unwrap().take() else {
            return Ok(None);
        };
        let p = current.ok_or_else(invalid)?;
        // No project discovery on the receiving side. A pipe message can
        // only descend from the already locked root, never bind or switch.
        let request = Request::received(&p.root, &relative)?;
        let original: String =
            p.db.query_row("SELECT file_key FROM nodes WHERE id=?", [&p.rid], |r| {
                r.get(0)
            })?;
        if request.identity != original {
            return err("SOURCE_CHANGED", "目录已不属于当前项目，请重新打开");
        }
        Ok(Some(request))
    }
}

impl Request {
    // WebView startup may have taken seconds. Never turn a vanished
    // index into a fresh bind or miss a newly created ancestor.
    fn recheck(&self) -> R<Self> {
        let now = resolve(&self.root.join(&self.relative))?;
        if (!self.bind && (now.bind || self.identity != now.identity))
            || (self.bind && key(&self.root)? != self.identity)
        {
            return err("SOURCE_CHANGED", "项目位置已改变，请重新选择目录");
        }
        Ok(now)
    }

    fn received(root: &Path, relative: &Path) -> R<Self> {
        let mut dir = root.to_owned();
        let identity = key(root)?;
        if !marker(root, ".filemind")? {
            return err("SOURCE_CHANGED", "当前项目索引已移走，请重新打开");
        }
        for part in relative.components() {
            let Component::Normal(name) = part else {
                return Err(invalid());
            };
            safe(name.to_str().ok_or_else(invalid)?)?;
            dir.push(name);
            if !normal(&dir)?.is_dir() || marker(&dir, ".filemind")? {
                return err("SOURCE_CHANGED", "目录已不属于当前项目，请重新打开");
            }
        }
        let canonical = fs::canonicalize(&dir)?;
        let relative = canonical.strip_prefix(root).map_err(|_| invalid())?;
        for part in relative {
            safe(part.to_str().ok_or_else(invalid)?)?;
        }
        Ok(Self {
            root: root.to_owned(),
            identity,
            bind: false,
            relative: relative.to_owned(),
        })
    }

    // A competing launch may acquire the project lock while both WebViews
    // initialize. Exit the second process only after the owner acknowledges.
    pub fn redirect(&self, _error: &Fault) -> bool {
        #[cfg(windows)]
        if matches!(_error.0, "INDEX_BUSY" | "NAME_CONFLICT") {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while std::time::Instant::now() < deadline {
                if pipe::send(&self.identity, &self.relative) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        false
    }

    pub fn finish(&self, p: &Project, opened: Option<Value>) -> Value {
        let mut node = p.rid.clone();
        let warning = self
            .locate(p, opened.is_some(), &mut node)
            .err()
            .map(|e| e.1);
        // A successful open always reaches the UI, even if a later component
        // disappeared. The caller also publishes any committed scan changes.
        json!({"sessionId":p.session, "nodeId":node, "project":opened, "warning":warning})
    }

    fn locate(&self, p: &Project, fresh: bool, node: &mut String) -> R<()> {
        if p.root != self.root || key(&p.root)? != self.identity {
            return err("SOURCE_CHANGED", "项目位置已改变，请重新打开");
        }
        let mut parts = self.relative.iter().peekable();
        while let Some(part) = parts.next() {
            let name = part.to_str().ok_or_else(invalid)?;
            safe(name)?;
            // open_with_scan already reconciled the root. Never drain the
            // background scan or traverse unrelated branches to reach a child.
            if !fresh || *node != p.rid {
                Scan::start(p, node)?.batch(p, true, |_| Ok(()))?;
            }
            let row: Option<(String, String, String)> =
                p.db.prepare_cached(
                    "SELECT id,index_mode,state FROM nodes WHERE parent_id=?1
                 AND ((kind='directory' AND name_key=?2) OR container_key=?2)",
                )?
                .query_row(params![node.as_str(), name_key(name)], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()?;
            let Some((child, mode, state)) = row else {
                return err("NOT_FOUND", "目标目录未收录，已定位到上级节点");
            };
            if state != "ok" {
                return err(
                    "SOURCE_CHANGED",
                    "目录或伴生文件已缺失、不可访问或有冲突，已定位到上级节点",
                );
            }
            *node = child;
            if mode == "entryOnly" && parts.peek().is_some() {
                return err(
                    "NOT_FOUND",
                    "该目录仅登记入口，未收录下级内容，已定位到目录入口",
                );
            }
        }
        Ok(())
    }
}
