use crate::{change::Plan, disk::*, project::*, scan::Scan};
use base64::Engine;
use chrono::Utc;
use notify::Watcher;
use serde_json::{json, Value as V};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, WindowEvent};

mod cache;
mod receipt;
mod transfer;
use cache::{Jobs, ReplayCache};

#[derive(Default)]
struct Inner {
    project: Option<Project>,
    launch: crate::launch::Inbox,
    clipboard: Option<transfer::Selection>,
    sources: HashMap<String, (PathBuf, String, Instant)>,
    previews: HashMap<String, (String, bool, Instant)>,
    plans: HashMap<String, Plan>,
    session_replies: ReplayCache,
    window_replies: ReplayCache,
    watcher: Option<notify::RecommendedWatcher>,
    manual_scan: Option<(String, String)>,
}
#[derive(Clone, Default)]
struct Service {
    inner: Arc<Mutex<Inner>>,
    jobs: Arc<Mutex<Jobs>>,
    job_changed: Arc<Condvar>,
    root_picker: Arc<Mutex<()>>,
}
fn recent_file(app: &AppHandle) -> R<PathBuf> {
    Ok(app.path().app_config_dir()
        .map_err(|e| Fault("IO_ERROR", e.to_string()))?
        .join("recent-projects.sqlite3"))
}
fn emit(app: &AppHandle, event: &str, v: V) {
    let _ = app.emit_to("main", event, json!({"apiVersion":1,"data":v}));
}
fn tree(app: &AppHandle, p: &Project, origin: &str) {
    if let Ok(rev) = p.rev() {
        emit(
            app,
            "fm:tree-changed",
            json!({"sessionId":p.session,"origin":origin,"revision":rev,"changedIds":[],"parentIds":[],"removedIds":[],"reset":true}),
        );
        let (count, _) = p.issue_counts().unwrap_or_default();
        emit(
            app,
            "fm:issues-changed",
            json!({"sessionId":p.session,"revision":rev,"count":count}),
        );
    }
}
fn checked_path(app: &AppHandle, p: &Project, uid: &str, rev: i64) -> R<PathBuf> {
    let result = p.open_path(uid);
    if p.rev()? != rev {
        tree(app, p, "external");
    }
    result
}
fn active(v: &V) -> bool {
    matches!(
        v["state"].as_str(),
        Some("queued" | "running" | "committing" | "cancelling")
    )
}

// A content save can wake the watcher just before its follow-up rename.
// Admit one write behind a scan, keeping the actual writers serialized.
fn preceding_scan(jobs: &HashMap<String, V>, session: &str, writing: bool) -> R<Option<String>> {
    let mut scan = None;
    for (id, job) in jobs {
        if job["sessionId"] != session || !active(job) {
            continue;
        }
        if !writing || job["op"] != "scan" {
            return err("INDEX_BUSY", "项目正在处理任务，请稍后重试");
        }
        scan = Some(id.clone());
    }
    Ok(scan)
}

fn pick_sources(app: &AppHandle, data: &V) -> R<Vec<PathBuf>> {
    let dialog = rfd::FileDialog::new();
    let dialog = match app.get_webview_window("main") {
        Some(window) => dialog.set_parent(&window),
        None => dialog,
    };
    let many = data["multiple"].as_bool().ok_or_else(invalid)?;
    let selected = match (field(data, "kind")?, many) {
        ("folder", false) => dialog.pick_folder().into_iter().collect(),
        ("folder", true) => dialog.pick_folders().unwrap_or_default(),
        ("file" | "any", false) => dialog.pick_file().into_iter().collect(),
        ("file" | "any", true) => dialog.pick_files().unwrap_or_default(),
        _ => return Err(invalid()),
    };
    if selected.len() > 100 {
        return Err(invalid());
    }
    Ok(selected)
}
impl Inner {
    fn clear_session(&mut self) {
        self.clipboard = None;
        self.sources = HashMap::new();
        self.previews = HashMap::new();
        self.plans = HashMap::new();
        self.manual_scan = None;
        self.session_replies = ReplayCache::default();
    }

    fn replay(&self, key: &str, cmd: &str, input: &V) -> R<Option<Result<V, V>>> {
        let bytes = match self.session_replies.get(key)? {
            Some(bytes) => Some(bytes),
            None => self.window_replies.get(key)?,
        };
        bytes.map(|bytes| receipt::replay(&bytes, cmd, input)).transpose()
    }

    fn issue(&mut self, p: PathBuf) -> R<V> {
        if p.to_str().is_none() {
            return err("INVALID_ARGUMENT", "暂不支持非 UTF-8 的来源路径");
        }
        normal(&p)?;
        let source_id = id();
        let k = key(&p)?;
        let info = json!({"sourceId":source_id,"name":name(&p).unwrap_or_default(),"displayPath":p,"kind":if p.is_dir(){"directory"}else{"file"},"expiresAt":(Utc::now()+chrono::Duration::minutes(10)).to_rfc3339()});
        self.sources.retain(|_, v| v.2.elapsed().as_secs() < 600);
        self.sources
            .insert(source_id, (fs::canonicalize(p)?, k, Instant::now()));
        Ok(info)
    }
    fn source(&self, s: &str) -> R<PathBuf> {
        let (p, k, _) = self
            .sources
            .get(s)
            .filter(|v| v.2.elapsed().as_secs() < 600)
            .ok_or_else(|| Fault("SOURCE_EXPIRED", "请重新选择来源".into()))?;
        if key(p)? != *k {
            return err("SOURCE_CHANGED", "来源文件发生改变");
        }
        Ok(p.clone())
    }
}
fn get_session<'a>(state: &'a Inner, d: &V) -> R<&'a Project> {
    state
        .project
        .as_ref()
        .filter(|p| d["sessionId"] == p.session)
        .ok_or_else(|| Fault("SESSION_CLOSED", "请重新打开项目".into()))
}
fn appearance(app: &AppHandle, d: &V, write: bool) -> R<V> {
    let path = app
        .path()
        .app_config_dir()
        .map_err(|_| invalid())?
        .join("appearance.json");
    let v: V = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({"version":0,"theme":"system","backgroundOpacity":1.0}));
    if !write {
        return Ok(v);
    }
    if v["version"] != d["expectedVersion"] {
        return err("STALE_VERSION", "设置已变更");
    }
    if !matches!(field(d, "theme")?, "dark" | "light" | "system" | "forest")
        || !d["backgroundOpacity"]
            .as_f64()
            .is_some_and(|val| (0.0..=1.0).contains(&val))
    {
        return Err(invalid());
    }
    let next = json!({"version":v["version"].as_u64().unwrap_or(0)+1,"theme":d["theme"],"backgroundOpacity":d["backgroundOpacity"]});
    let dir = path.parent().ok_or_else(invalid)?;
    fs::create_dir_all(dir)?;
    let f = tempfile::NamedTempFile::new_in(dir)?;
    fs::write(f.path(), next.to_string())?;
    f.persist(path).map_err(|e| e.error)?;
    emit(app, "fm:appearance-changed", next.clone());
    Ok(next)
}
impl Service {
    fn spawn(
        &self,
        app: &AppHandle,
        p: &Project,
        plan: Option<Plan>,
        node: String,
        initial: Option<Scan>,
        watcher: bool,
    ) -> R<V> {
        let jid = id();
        let session = p.session.clone();
        let app = app.clone();
        let s = self.clone();
        let op = plan
            .as_ref()
            .map(|v| v.input["op"].clone())
            .unwrap_or(json!("scan"));
        let mut jobs = self.jobs.lock().unwrap();
        let preceding = preceding_scan(&jobs.active, &session, plan.is_some())?;
        if !watcher {
            jobs.finished.prepare()?;
        }
        let mut job = json!({"jobId":jid,"sessionId":session,"seq":0,"processed":0,"total":null,"bytesCopied":"0","state":"queued","op":op});
        jobs.active.insert(jid.clone(), job.clone());
        drop(jobs);
        let reference = json!({"sessionId":session,"jobId":jid});
        std::thread::spawn(move || {
            let mut last = Instant::now() - Duration::from_secs(1);
            let mut progress = |n: u64, b: u64, commit: bool| -> R<()> {
                let mut jobs = s.jobs.lock().unwrap();
                if jobs.active.get(&jid).is_none_or(|j| j["state"] == "cancelling") {
                    return err("IO_ERROR", "任务已取消");
                }
                job["processed"] = json!(n);
                job["bytesCopied"] = json!(b.to_string());
                if commit || last.elapsed().as_millis() >= 100 {
                    last = Instant::now();
                    job["seq"] = json!(job["seq"].as_u64().unwrap() + 1);
                    job["state"] = json!(if commit { "committing" } else { "running" });
                    jobs.active.insert(jid.clone(), job.clone());
                    emit(&app, "fm:job-changed", job.clone());
                }
                Ok(())
            };
            let mut project_bin = false;
            let result = (|| -> R<(String, i64)> {
                if let Some(scan) = preceding {
                    // Do not hold the project lock while waiting for the scan.
                    let _guard = s.job_changed.wait_while(s.jobs.lock().unwrap(), |jobs| {
                        jobs.active.contains_key(&scan)
                            && jobs.active.get(&jid).is_some_and(|job| job["state"] == "queued")
                    }).unwrap();
                }
                progress(0, 0, false)?;
                let ctx = json!({"sessionId":session});
                if let Some(plan) = plan {
                    let st = s.inner.lock().unwrap();
                    let p = get_session(&st, &ctx)?;
                    let uid = p.apply(&plan, &jid, &mut progress)?;
                    if plan.input["op"] == "trash" {
                        project_bin = p.root.join(".filemind-recycle").join(&jid).is_dir();
                    }
                    tree(&app, p, "user");
                    return Ok((uid, p.rev()?));
                }
                let mut scan = match initial {
                    Some(scan) => scan,
                    None => {
                        let st = s.inner.lock().unwrap();
                        Scan::refresh(get_session(&st, &ctx)?, &node)?
                    }
                };
                while !scan.done() {
                    let st = s.inner.lock().unwrap();
                    let p = get_session(&st, &ctx)?;
                    let dirty = scan.batch(p, false, |n| progress(n, 0, false))?;
                    if dirty {
                        tree(&app, p, "external");
                    }
                    drop(st);
                    std::thread::yield_now();
                }
                progress(scan.processed, 0, false)?;
                let st = s.inner.lock().unwrap();
                let p = get_session(&st, &ctx)?;
                tree(&app, p, "external");
                Ok((node, p.rev()?))
            })();
            let should_sync = result.is_err();
            let mut jobs = s.jobs.lock().unwrap();
            if !jobs.active.contains_key(&jid) {
                return;
            }
            job["seq"] = json!(jobs.active[&jid]["seq"].as_u64().unwrap_or(0) + 1);
            match result {
                Ok((uid, rev)) => {
                    if job["op"] == "trash" {
                        job["projectBin"] = json!(project_bin);
                    }
                    job["state"] = json!("succeeded");
                    job["resultNodeId"] = json!(uid);
                    job["revision"] = json!(rev);
                }
                Err(_) if jobs.active[&jid]["state"] == "cancelling" => job["state"] = json!("cancelled"),
                Err(e) => {
                    job["state"] = json!(if e.0 == "REPAIR_REQUIRED" {
                        "needsRepair"
                    } else {
                        "failed"
                    });
                    job["error"] = e.json();
                }
            }
            jobs.finish(jid, &job, watcher);
            drop(jobs);
            s.job_changed.notify_all();
            if should_sync {
                let st = s.inner.lock().unwrap();
                if let Some(p) = st.project.as_ref().filter(|p| p.session == session) {
                    tree(&app, p, "recovery");
                }
            }
            emit(&app, "fm:job-changed", job);
        });
        Ok(reference)
    }
    fn open_project(&self, app: &AppHandle, st: &mut Inner, path: &std::path::Path, bind: bool,
        pin: Option<&crate::recent_projects::IndexPin>) -> R<V> {
        if st.project.is_some() {
            return err("INDEX_BUSY", "请先关闭当前项目");
        }
        let watcher_service = self.clone();
        let handle = app.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        // Bound the notification backlog independently of the number of writes.
        // A storm or lost OS event degrades to one full reconciliation.
        let changed = Arc::new(Mutex::new(Some(HashSet::<PathBuf>::new())));
        let inbox = changed.clone();
        // Subscribe before the first directory snapshot, including on reopen.
        // Changes during startup are queued until the initial job finishes.
        normal(path).map_err(path_error("读取根目录", path))?;
        let watch_path = fs::canonicalize(path).map_err(path_error("解析根目录", path))?;
        let root = watch_path.clone();
        let watcher =
            notify::RecommendedWatcher::new(move |event: notify::Result<notify::Event>| {
                let mut guard = inbox.lock().unwrap();
                match event {
                    Ok(e) if !e.need_rescan() && !e.paths.is_empty() => {
                        if matches!(e.kind, notify::EventKind::Access(_)) {
                            return;
                        }
                        if let Some(paths) = guard.as_mut() {
                            for path in e.paths {
                                if let Ok(relative) = path.strip_prefix(&root) {
                                    if relative.iter().any(|s| s.to_str().is_some_and(internal_name)) {
                                        continue;
                                    }
                                    if relative.parent().is_some_and(|parent| parent.iter()
                                        .any(|s| !s.to_str().is_some_and(|n| safe(n).is_ok()))) {
                                        *guard = None;
                                        break;
                                    }
                                }
                                if let Some(parent) = path.parent() {
                                    paths.insert(parent.to_owned());
                                }
                                if paths.len() > 64 {
                                    *guard = None;
                                    break;
                                }
                            }
                        }
                    }
                    _ => *guard = None,
                }
                if !guard.as_ref().is_some_and(HashSet::is_empty) {
                    let _ = tx.try_send(());
                }
            }, notify::Config::default().with_follow_symlinks(false)).and_then(|mut watcher| {
                watcher.watch(&watch_path, notify::RecursiveMode::Recursive)?;
                Ok(watcher)
            });
        let (p, scan) = match pin {
            Some(pin) => Project::open_pinned(path, false, &path.join(".filemind"), Some(pin))?,
            None => Project::open_with_scan(path, bind)?,
        };
        let first = p.page(&json!({"nodeId":p.rid,"limit":100,"cursor":null}), false)?;
        let sid = p.session.clone();
        st.watcher = watcher.ok();
        let polling = st.watcher.is_none();
        std::thread::spawn(move || loop {
            if polling {
                // Volumes that reject recursive notifications still converge.
                std::thread::sleep(Duration::from_secs(5));
            } else if rx.recv().is_err() {
                return;
            } else {
                std::thread::sleep(Duration::from_millis(150));
            }
            loop {
                let st = watcher_service.inner.lock().unwrap();
                let Some(p) = st.project.as_ref().filter(|p| p.session == sid) else {
                    return;
                };
                if !watcher_service.jobs.lock().unwrap().active.is_empty() {
                    drop(st);
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                let parents = if polling {
                    None
                } else {
                    let mut queue = changed.lock().unwrap();
                    while rx.try_recv().is_ok() {}
                    std::mem::replace(&mut *queue, Some(HashSet::new()))
                };
                let scan = parents.as_ref().and_then(|paths| Scan::changes(p, paths).ok());
                if !scan.as_ref().is_some_and(Scan::done) {
                    let _ = watcher_service.spawn(&handle, p, None, p.rid.clone(), scan, true);
                }
                break;
            }
        });
        let session = p.session.clone();
        if !scan.done() {
            self.spawn(app, &p, None, p.rid.clone(), Some(scan), false)?;
        }
        st.launch.listen(app, &p);
        st.project = Some(p);
        let mut state =
            self.dispatch(app, st, "project_state", &json!({"sessionId":session}))?;
        state["firstPage"] = first;
        let project = st.project.as_ref().unwrap();
        if let Err(error) = recent_file(app).and_then(|file| {
            crate::recent_projects::remember(&file, &project.root, &project.project_id)
        }) {
            eprintln!("无法保存最近项目：{}", error.1);
        }
        Ok(state)
    }
    fn dispatch(&self, app: &AppHandle, st: &mut Inner, cmd: &str, d: &V) -> R<V> {
        match cmd {
            "shell_menu_get" => return crate::shell_menu::status(),
            "shell_menu_set" => return crate::shell_menu::set(d["enabled"].as_bool().ok_or_else(invalid)?),
            "clipboard_write" => return transfer::write(app, st, d),
            "clipboard_read" => return transfer::read(app, st, d),
            "project_launch" => {
                let Some(req) = st.launch.take(st.project.as_ref())? else {
                    return Ok(V::Null);
                };
                let opened = if st.project.is_none() {
                    match self.open_project(app, st, &req.root, req.bind, None) {
                        Ok(project) => Some(project),
                        Err(e) if req.redirect(&e) => { app.exit(0); return Ok(V::Null); }
                        Err(e) => return Err(e),
                    }
                } else { None };
                let p = st.project.as_ref().unwrap();
                let before = p.rev()?;
                let result = req.finish(p, opened);
                if p.rev()? != before { tree(app, p, "external"); }
                return Ok(result);
            }
            "project_recent_list" => return crate::recent_projects::list(&recent_file(app)?),
            "project_recent_open" => {
                if st.project.is_some() {
                    return err("INDEX_BUSY", "请先关闭当前项目");
                }
                let (root, pin) = crate::recent_projects::resolve(&recent_file(app)?, field(d, "recentId")?)?;
                return self.open_project(app, st, &root, false, Some(&pin));
            }
            "appearance_get" | "appearance_set" => {
                return appearance(app, d, cmd == "appearance_set")
            }
            "project_preview" => {
                let sid = field(d, "sourceId")?;
                let p = st.source(sid)?;
                let db = p.join(".filemind");
                let bind = !db.try_exists()?;
                let mut status = if bind { "new" } else { "ready" };
                if !bind {
                    match open_index_file(
                        &db,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                    )
                    .and_then(|db| validate(&db))
                    {
                        Ok(()) => {}
                        Err(Fault("INDEX_INVALID", _)) => status = "foreign",
                        Err(error) => return Err(error),
                    }
                }
                if bind && p.join(".filemind.json").exists() {
                    status = "foreign"
                }
                let preview = id();
                st.previews.retain(|_, v| v.2.elapsed().as_secs() < 120);
                st.previews
                    .insert(preview.clone(), (sid.into(), bind, Instant::now()));
                let samples = fs::read_dir(&p)?
                    .filter_map(|e| {
                        let file = e.ok()?;
                        let n = name(&file.path()).ok()?;
                        if office_owner_name(&n) && file.file_type().ok()?.is_file() {
                            return None;
                        }
                        Some(n)
                    })
                    .filter(|n| safe(n).is_ok())
                    .take(6)
                    .collect::<Vec<_>>();
                return Ok(
                    json!({"previewId":preview,"expiresAt":(Utc::now()+chrono::Duration::minutes(2)).to_rfc3339(),"displayRoot":p.to_string_lossy().trim_start_matches(r"\\?\"),"status":status,"choices":if status=="foreign"{vec![]}else if bind{vec!["bind"]}else{vec!["open"]},"sampleNames":samples,"warnings":[]}),
                );
            }
            "project_open" => {
                if st.project.is_some() {
                    return err("INDEX_BUSY", "请先关闭当前项目");
                }
                let (sid, bind, _) = st
                    .previews
                    .remove(field(d, "previewId")?)
                    .filter(|v| v.2.elapsed().as_secs() < 120)
                    .ok_or_else(|| Fault("PLAN_EXPIRED", "请重新选择目录".into()))?;
                if d["mode"] != if bind { "bind" } else { "open" } {
                    return Err(invalid());
                }
                let path = st.source(&sid)?;
                return self.open_project(app, st, &path, bind, None);
            }
            _ => {}
        }
        let p = get_session(st, d)?;
        let rev = p.rev()?;
        match cmd {
            "project_state" => {
                let active_ids = self
                    .jobs
                    .lock()
                    .unwrap()
                    .active
                    .values()
                    .filter(|v| active(v) && v["sessionId"] == p.session)
                    .map(|v| v["jobId"].clone())
                    .collect::<Vec<_>>();
                let (issues, missing) = p.issue_counts()?;
                Ok(
                    json!({"projectId":p.project_id,"sessionId":p.session,"readOnly":false,"revision":rev,"root":p.get(&p.rid)?,"activeJobIds":active_ids,"issueCount":issues,"missingCount":missing}),
                )
            }
            "project_close" => {
                // This lock is acquired only between scan transactions. Dropping the
                // session here retires its scan. Mutating file jobs must finish first.
                if self
                    .jobs
                    .lock()
                    .unwrap()
                    .active
                    .values()
                    .any(|j| active(j) && j["op"] != "scan")
                {
                    return err("INDEX_BUSY", "请等待任务完成或先取消");
                }
                st.watcher = None;
                st.launch.close();
                st.project = None;
                st.clear_session();
                *self.jobs.lock().unwrap() = Jobs::default();
                Ok(json!({"closed":true}))
            }
            "nodes_search" => p.page(d, true),
            "directory_info" => p.directory_info(field(d, "nodeId")?),
            "directory_describe" => {
                let result = p.describe_directory(field(d, "nodeId")?, d)?;
                if result["revision"] != rev {
                    tree(app, p, "user");
                }
                Ok(result)
            }
            "nodes_children" => {
                let uid = field(d, "nodeId")?;
                let node = p.get(uid)?;
                // Prioritize a newly expanded folder over the pending depth-first walk.
                // One level only, so an expansion never waits for a whole subtree.
                if node["kind"] == "directory" && node["scan"] == "unscanned" {
                    let mut level = Scan::start(p, uid)?;
                    if level.batch(p, true, |_| Ok(()))? {
                        tree(app, p, "external");
                    }
                }
                p.page(d, false)
            }
            "issues_list" => p.issues_page(d),
            "issue_ignore" => {
                let result = p.ignore_issue(field(d, "issueId")?)?;
                emit(
                    app,
                    "fm:issues-changed",
                    json!({"sessionId":p.session,"revision":result["revision"],"count":p.issue_counts()?.0}),
                );
                Ok(result)
            }
            "change_preview" => {
                let change = &d["change"];
                let external = if change["op"] == "import" {
                    Some(st.source(field(change, "sourceId")?)?)
                } else {
                    None
                };
                let plan = p.plan(change, external)?;
                let v = plan.output.clone();
                st.plans.retain(|_, v| v.expires > Utc::now());
                st.plans.insert(field(&v, "planId")?.into(), plan);
                Ok(v)
            }
            "change_commit" => {
                let pid = field(d, "planId")?;
                let commit_key = format!("plan:{pid}");
                if let Some(j) = st.session_replies.get(&commit_key)? {
                    return serde_json::from_slice(&j).map_err(|_| invalid());
                }
                let plan = st
                    .plans
                    .get(pid)
                    .filter(|x| x.expires > Utc::now())
                    .ok_or_else(|| Fault("PLAN_EXPIRED", "计划已过期，请重试".into()))?;
                let mut accepted = plan.clone();
                if accepted.input["op"] == "trash" {
                    accepted.input["allowProjectBin"] = json!(d["allowProjectBin"] == true);
                }
                let j = self.spawn(app, p, Some(accepted), String::new(), None, false)?;
                st.plans.remove(pid);
                st.session_replies.insert(commit_key, j.to_string().into_bytes());
                Ok(j)
            }
            "change_unindexed" => {
                let plan = st
                    .plans
                    .get(field(d, "planId")?)
                    .filter(|plan| plan.expires > Utc::now())
                    .ok_or_else(|| Fault("PLAN_EXPIRED", "计划已过期，请重试".into()))?;
                let limit = d["limit"]
                    .as_u64()
                    .and_then(|limit| usize::try_from(limit).ok())
                    .filter(|limit| (1..=500).contains(limit))
                    .ok_or_else(invalid)?;
                let prefix = format!(
                    "{}-{limit}-{}:",
                    plan.output["planId"].as_str().unwrap_or_default(),
                    plan.output["revision"].as_i64().unwrap_or_default()
                );
                let offset = if d["cursor"].is_null() {
                    0
                } else {
                    field(d, "cursor")?
                        .strip_prefix(&prefix)
                        .and_then(|value| value.parse::<usize>().ok())
                        .filter(|offset| *offset <= plan.unindexed.len())
                        .ok_or_else(|| Fault("CURSOR_STALE", "清单已变化，请重新核对".into()))?
                };
                let end = (offset + limit).min(plan.unindexed.len());
                let items = plan.unindexed[offset..end]
                    .iter()
                    .map(|path| json!(path))
                    .collect::<Vec<_>>();
                let next = if end < plan.unindexed.len() {
                    Some(format!("{prefix}{end}"))
                } else {
                    None
                };
                Ok(json!({"revision":plan.output["revision"],"items":items,"nextCursor":next}))
            }
            "sync_scan" => {
                let uid = field(d, "nodeId")?;
                if let Some((scope, jid)) = &st.manual_scan {
                    if scope == uid && self.jobs.lock().unwrap().active.get(jid)
                        .is_some_and(|j| j["sessionId"] == p.session && active(j) && j["state"] != "cancelling") {
                        return Ok(json!({"sessionId":p.session,"jobId":jid}));
                    }
                }
                let job = self.spawn(app, p, None, uid.into(), None, false)?;
                st.manual_scan = Some((uid.into(), field(&job, "jobId")?.into()));
                Ok(job)
            }
            _ => {
                let uid = field(d, "nodeId")?;
                let n = p.get(uid)?;
                match cmd {
                    "node_get" => {
                        let mut ancestors = p.chain(uid)?;
                        ancestors.pop();
                        Ok(json!({"revision":rev,"node":n,"ancestors":ancestors}))
                    }
                    "content_write" => {
                        let v = p.write_content(uid, d)?;
                        tree(app, p, "user");
                        Ok(v)
                    }
                    "node_title" | "node_collapse" => {
                        if d["expectedVersion"] != n["version"] {
                            return err("STALE_VERSION", "该节点已更新，请刷新");
                        }
                        if cmd == "node_collapse" {
                            p.collapse(&n, d["collapsed"].as_bool().ok_or_else(invalid)?)?;
                        } else {
                            p.legacy_title(&n, d)?;
                        }
                        let revision = p.rev()?;
                        if revision != rev {
                            tree(app, p, if cmd == "node_collapse" { "external" } else { "user" });
                        }
                        Ok(json!({"node":p.get(uid)?, "revision":revision}))
                    }
                    "content_read" => Ok(read(&checked_path(app, p, uid, rev)?)?.0),
                    "image_preview" => {
                        let edge = d["maxEdge"]
                            .as_u64()
                            .filter(|x| (32..=2048).contains(x))
                            .ok_or_else(invalid)? as u32;
                        let unsupported =
                            || Fault("UNSUPPORTED_CONTENT", "不能生成图片预览".into());
                        let path = checked_path(app, p, uid, rev)?;
                        if kind(&path) != "image" {
                            return Err(unsupported());
                        }
                        let mut reader = image::ImageReader::open(path)?;
                        let mut limits = image::Limits::default();
                        limits.max_alloc = Some(128 * 1024 * 1024);
                        reader.limits(limits);
                        let image = reader
                            .decode()
                            .map_err(|_| unsupported())?
                            .thumbnail(edge, edge);
                        let mut out = std::io::Cursor::new(Vec::new());
                        image
                            .write_to(&mut out, image::ImageFormat::Png)
                            .map_err(|_| unsupported())?;
                        if out.position() > 2097152 {
                            return Err(unsupported());
                        }
                        Ok(
                            json!({"mime":"image/png","base64":base64::engine::general_purpose::STANDARD.encode(out.into_inner())}),
                        )
                    }
                    "node_open" => {
                        if d["action"] == "projectBin" && uid == p.rid {
                            let dir = p.recycle_dir()?;
                            open::that_detached(shell_path(&dir)?)?;
                            return Ok(json!({"launched":true}));
                        }
                        let path = checked_path(app, p, uid, rev)?;
                        match field(d, "action")? {
                            "reveal" => crate::platform::reveal(&path)?,
                            "open" => match kind(&path) {
                                "url" => {
                                    let v = read(&path)?.0;
                                    open::that_detached(field(&v["content"], "url")?)?;
                                }
                                "file" if !crate::associations::can_open(&path) =>
                                {
                                    return err("FORBIDDEN", "该类型仅支持在资源管理器中定位")
                                }
                                _ => crate::platform::open_path(&path)?,
                            },
                            _ => return Err(invalid()),
                        }
                        Ok(json!({"launched":true}))
                    }
                    _ => err("FORBIDDEN", "此操作暂未开放"),
                }
            }
        }
    }
    fn job_request(&self, cmd: &str, d: &V) -> R<V> {
        let jid = field(d, "jobId")?;
        let sid = field(d, "sessionId")?;
        let missing = || Fault("NOT_FOUND", "任务不存在或已结束".into());
        {
            let mut jobs = self.jobs.lock().unwrap();
            if let Some(job) = jobs.active.get_mut(jid) {
                if job["sessionId"] != sid {
                    return Err(missing());
                }
                if cmd == "job_cancel" && job["state"] != "cancelling" {
                    if job["state"] == "committing" {
                        return err("TOO_LATE", "任务已进入提交阶段");
                    }
                    job["state"] = json!("cancelling");
                    job["seq"] = json!(job["seq"].as_u64().unwrap() + 1);
                    self.job_changed.notify_all();
                }
                return Ok(job.clone());
            }
            if let Some(job) = jobs.terminal(jid)? {
                return if job["sessionId"] == sid { Ok(job) } else { Err(missing()) };
            }
        }
        // Never acquire the project lock while holding the jobs lock. After
        // reopen the only durable evidence is an unresolved operation.
        if cmd != "job_get" {
            return Err(missing());
        }
        let st = self.inner.lock().unwrap();
        let p = get_session(&st, d)?;
        use rusqlite::OptionalExtension;
        let op: Option<String> = p.db.query_row(
            "SELECT json_extract(steps_json,'$.op') FROM operations
             WHERE id=? AND phase='needsRepair' AND json_type(steps_json,'$.op')='text'",
            [jid], |row| row.get(0),
        ).optional()?;
        let op = op.filter(|v| matches!(v.as_str(),
            "create" | "import" | "copy" | "rename" | "move" | "trash" | "attach" | "relink" | "indexMode"
        )).ok_or_else(missing)?;
        Ok(json!({"sessionId":sid,"jobId":jid,"op":op,"state":"needsRepair",
            "seq":0,"processed":0,"total":null,"bytesCopied":"0",
            "error":Fault("REPAIR_REQUIRED","上次操作中断，请在「目录状态」中查看相关路径".into()).json()}))
    }

    fn handle(&self, app: AppHandle, cmd: &str, request: V) -> Result<V, V> {
        let rid = &request["requestId"];
        let d = &request["data"];
        let fail = |error: Fault| {
            #[cfg(all(windows, feature = "portable"))]
            let error = if error.0 == "ACCESS_DENIED"
                && matches!(cmd, "project_pick_open" | "project_recent_open" | "project_open" | "project_launch")
                && crate::platform::low_integrity()
            {
                Fault(error.0, format!(
                    "{}\nFileMind 正以低完整性运行。请将原 ZIP 重新解压到个人「下载」文件夹，再从那里启动 FileMind.exe。",
                    error.1
                ))
            } else {
                error
            };
            json!({"requestId":rid,"apiVersion":1,"error":error.json()})
        };
        let pass = |data: V| json!({"requestId":rid,"apiVersion":1,"data":data});
        if request["apiVersion"] != 1 {
            return Err(fail(Fault(
                "UNSUPPORTED_VERSION",
                "不支持的接口版本".into(),
            )));
        }
        let request_id = field(&request, "requestId").map_err(fail)?;
        if matches!(cmd, "job_get" | "job_cancel") {
            return self.job_request(cmd, d).map(pass).map_err(fail);
        }
        // A retried pick waits for the first result, including cancellation.
        let _picker = matches!(cmd, "project_pick_open" | "sources_pick")
            .then(|| self.root_picker.lock().unwrap());
        let mut state = self.inner.lock().unwrap();
        let key = format!("request:{request_id}");
        if let Some(result) = state.replay(&key, cmd, d).map_err(fail)? {
            return result;
        }
        let window_write = matches!(cmd, "project_open" | "project_pick_open" | "project_launch" | "shell_menu_set"
            | "project_recent_open" | "project_close" | "appearance_set");
        let session_write = matches!(cmd, "node_title" | "node_collapse" | "change_commit"
            | "clipboard_write" | "directory_describe" | "content_write" | "sync_scan" | "issue_ignore");
        if window_write {
            state.window_replies.prepare().map_err(fail)?;
        } else if session_write {
            state.session_replies.prepare().map_err(fail)?;
        }
        let result = if cmd == "sources_pick" {
            drop(state);
            #[cfg(all(test, windows))]
            let selected = if let Some(fixture) = app.try_state::<desktop_test::Fixture>() {
                Ok(vec![fixture.next()])
            } else {
                pick_sources(&app, d)
            };
            #[cfg(not(all(test, windows)))]
            let selected = pick_sources(&app, d);
            state = self.inner.lock().unwrap();
            selected.and_then(|selected| {
                let sources = selected
                    .into_iter()
                    .filter(|p| !office_owner_file(p))
                    .map(|p| state.issue(p))
                    .collect::<R<Vec<_>>>()?;
                Ok(json!({"sources":sources}))
            })
        } else if cmd == "project_pick_open" && state.project.is_none() {
            drop(state);
            #[cfg(all(test, windows))]
            let selected = if let Some(fixture) = app.try_state::<desktop_test::Fixture>() {
                Ok(Some(fixture.next()))
            } else {
                crate::platform::pick(&app)
            };
            #[cfg(not(all(test, windows)))]
            let selected = crate::platform::pick(&app);
            state = self.inner.lock().unwrap();
            selected.and_then(|path| match path {
                None => Ok(V::Null),
                Some(root) => {
                    let index = root.join(".filemind");
                    let bind = !index.try_exists().map_err(path_error("检查项目索引", &index))?;
                    self.open_project(&app, &mut state, &root, bind, None)
                }
            })
        } else if cmd == "project_pick_open" {
            err("INDEX_BUSY", "请先关闭当前项目")
        } else {
            self.dispatch(&app, &mut state, cmd, d)
        }.map(pass).map_err(fail);
        if window_write {
            state.window_replies.insert(key, receipt::encode(cmd, d, &result));
        } else if session_write {
            state.session_replies.insert(key, receipt::encode(cmd, d, &result));
        }
        result
    }
}
macro_rules! endpoints{
 ($($name:ident),+) => {
 $(#[tauri::command]
 async fn $name(app:AppHandle,window:tauri::Window,request:V)->Result<V,V>{
 if window.label()!="main"{return Err(json!({"apiVersion":1,"requestId":request["requestId"],"error":Fault("FORBIDDEN","无权调用".into()).json()}))}
 let svc=app.state::<Service>().inner().clone();
 tauri::async_runtime::spawn_blocking(move||svc.handle(app,stringify!($name),request)).await.map_err(|_|json!("internal error"))?
 })+
  fn handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>)->bool + Send + Sync + 'static {
    tauri::generate_handler![$($name),+]
  }
 }
}
#[cfg(all(test, windows))]
mod desktop_test;

#[test]
fn only_one_write_can_queue_behind_a_scan() {
    let mut jobs = HashMap::from([(
        "watch".to_owned(),
        json!({"sessionId":"s","op":"scan","state":"running"}),
    )]);
    assert_eq!(preceding_scan(&jobs, "s", true).unwrap().as_deref(), Some("watch"));
    assert!(matches!(preceding_scan(&jobs, "s", false), Err(Fault("INDEX_BUSY", _))));
    jobs.insert("save".to_owned(), json!({"sessionId":"s","op":"rename","state":"queued"}));
    assert!(matches!(preceding_scan(&jobs, "s", true), Err(Fault("INDEX_BUSY", _))));
    jobs.get_mut("watch").unwrap()["state"] = json!("succeeded");
    assert!(matches!(preceding_scan(&jobs, "s", true), Err(Fault("INDEX_BUSY", _))));
    jobs.get_mut("save").unwrap()["state"] = json!("cancelled");
    assert!(preceding_scan(&jobs, "s", true).unwrap().is_none());
}

#[cfg(test)]
mod issue_command_tests {
    use super::*;

    #[test]
    fn issue_ignore_validates_session_and_issue_id() {
        let dir = tempfile::TempDir::new().unwrap();
        fs::write(dir.path().join("missing.txt"), "present").unwrap();
        let p = Project::open(dir.path(), true).unwrap();
        let mut inner = Inner::default();
        assert!(matches!(
            get_session(&inner, &json!({"sessionId":p.session})),
            Err(Fault("SESSION_CLOSED", _))
        ));
        inner.project = Some(p);
        assert!(matches!(
            get_session(&inner, &json!({"sessionId":"wrong-session"})),
            Err(Fault("SESSION_CLOSED", _))
        ));
        let session = inner.project.as_ref().unwrap().session.clone();
        let current = get_session(&inner, &json!({"sessionId":session})).unwrap();
        assert!(matches!(
            current.ignore_issue("not-an-issue"),
            Err(Fault("NOT_FOUND", _))
        ));
        assert!(matches!(field(&json!({"issueId":""}), "issueId"), Err(Fault("INVALID_ARGUMENT", _))));
    }
}

fn configure_window(context: &mut tauri::Context<tauri::Wry>) {
    // Relative app directory overrides resolve against the executable, even
    // when Explorer or a shortcut supplies a different working directory.
    #[cfg(all(windows, feature = "portable"))]
    let profile = Some(PathBuf::from(crate::portable::DATA_DIR));
    #[cfg(not(all(windows, feature = "portable")))]
    let profile = std::env::var_os("FILEMIND_DATA_DIR").map(PathBuf::from);
    if let Some(dir) = profile {
        context.config_mut().app.app_directories_override =
            Some(tauri::utils::config::AppDirectoriesOverride::Root(dir));
    }
    // Take ownership of creation so WebView2 failures reach the user instead
    // of panicking in Tauri's automatic window setup in a console-less EXE.
    context.config_mut().app.windows[0].create = false;
}

fn show_main(app: &tauri::App) -> tauri::Result<()> {
    let interval = crate::platform::double_click_ms();
    tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
        .initialization_script(format!("window.fileMindDoubleClickMs={interval};"))
        .build()?;
    Ok(())
}

fn startup_failed(error: impl std::fmt::Display) -> ! {
    let hint = if cfg!(unix) {
        "请检查应用数据目录的写入权限、桌面会话和系统 WebView 运行环境。"
    } else if cfg!(feature = "portable") {
        "请把压缩包完整解压到可写目录，确认能在程序旁创建 .filemind-data 文件夹，并检查 WebView2 运行时。"
    } else {
        "请检查应用数据目录的写入权限和 WebView2 运行时。"
    };
    let message = format!("无法打开 FileMind 窗口。{hint}\n\n{error}");
    eprintln!("{message}");
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("FileMind 启动失败")
        .set_description(message)
        .show();
    std::process::exit(1)
}

pub fn run() {
    #[cfg(all(windows, feature = "portable"))]
    if let Err(error) =
        std::env::current_exe().and_then(|exe| crate::portable::configure_sqlite(&exe))
    {
        startup_failed(format!("无法初始化索引临时目录。{error}"));
    }
    let mut context = tauri::generate_context!();
    configure_window(&mut context);
    tauri::Builder::default()
        .manage(Service::default())
        .setup(|app| {
            if let Err(error) = show_main(app) {
                startup_failed(error);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(DragDropEvent::Drop { paths, position }) = event {
                let service = window.state::<Service>().inner().clone();
                let paths = paths.clone();
                let app = window.app_handle().clone();
                let position = *position;
                std::thread::spawn(move || {
                    let mut inputs = paths
                        .into_iter()
                        .take(100)
                        .filter(|p| !office_owner_file(p))
                        .peekable();
                    // An owner-only drop is intentional filtering, not a read error.
                    if inputs.peek().is_none() {
                        return;
                    }
                    let mut st = service.inner.lock().unwrap();
                    let sources = inputs.filter_map(|p| st.issue(p).ok()).collect::<Vec<_>>();
                    emit(
                        &app,
                        "fm:sources-dropped",
                        json!({"sources":sources,"position":{"x":position.x,"y":position.y}}),
                    );
                });
            }
        })
        .invoke_handler(handler())
        .run(context)
        .unwrap_or_else(|error| startup_failed(error));
}
endpoints!(
    shell_menu_get,
    shell_menu_set,
    clipboard_write,
    clipboard_read,
    project_launch,
    sources_pick,
    project_preview,
    project_open,
    project_pick_open,
    project_recent_list,
    project_recent_open,
    project_state,
    project_close,
    nodes_children,
    nodes_search,
    directory_info,
    directory_describe,
    node_get,
    node_title,
    node_collapse,
    node_open,
    content_read,
    content_write,
    image_preview,
    change_preview,
    change_unindexed,
    change_commit,
    job_get,
    job_cancel,
    sync_scan,
    issues_list,
    issue_ignore,
    appearance_get,
    appearance_set
);
