use crate::{change::Plan, disk::*, project::*};
use base64::Engine;
use chrono::Utc;
use notify::Watcher;
use serde_json::{json, Value as V};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, WindowEvent};

#[derive(Default)]
struct Inner {
    project: Option<Project>,
    sources: HashMap<String, (PathBuf, String, Instant)>,
    previews: HashMap<String, (String, bool, Instant)>,
    plans: HashMap<String, Plan>,
    commits: HashMap<String, V>,
    receipts: HashMap<String, (String, V, Result<V, V>)>,
    watcher: Option<notify::RecommendedWatcher>,
}
#[derive(Clone, Default)]
struct Service {
    inner: Arc<Mutex<Inner>>,
    jobs: Arc<Mutex<HashMap<String, V>>>,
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
        let count =
            p.db.query_row("SELECT count(*) FROM issues", [], |r| r.get::<_, usize>(0))
                .unwrap_or(0);
        emit(
            app,
            "fm:issues-changed",
            json!({"sessionId":p.session,"revision":rev,"count":count}),
        );
    }
}
fn active(v: &V) -> bool {
    matches!(
        v["state"].as_str(),
        Some("queued" | "running" | "committing" | "cancelling")
    )
}
impl Inner {
    fn issue(&mut self, p: PathBuf) -> R<V> {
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
    fn spawn(&self, app: &AppHandle, p: &Project, plan: Option<Plan>, node: String) -> R<V> {
        let jid = id();
        let session = p.session.clone();
        let app = app.clone();
        let s = self.clone();
        let op = plan
            .as_ref()
            .map(|v| v.input["op"].clone())
            .unwrap_or(json!("scan"));
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(j) = jobs
            .values()
            .find(|v| v["sessionId"] == session && active(v))
        {
            if op == "scan" && j["op"] == "scan" {
                return Ok(json!({"sessionId":session,"jobId":j["jobId"]}));
            }
            return err("INDEX_BUSY", "项目正在处理任务，请稍后重试");
        }
        let mut job = json!({"jobId":jid,"sessionId":session,"seq":0,"processed":0,"total":null,"bytesCopied":"0","state":"queued","op":op});
        jobs.insert(jid.clone(), job.clone());
        drop(jobs);
        let reference = json!({"sessionId":session,"jobId":jid});
        std::thread::spawn(move || {
            let mut last = Instant::now() - Duration::from_secs(1);
            let mut progress = |n: u64, b: u64, commit: bool| -> R<()> {
                let mut jobs = s.jobs.lock().unwrap();
                if jobs[&jid]["state"] == "cancelling" {
                    return err("IO_ERROR", "任务已取消");
                }
                job["processed"] = json!(n);
                job["bytesCopied"] = json!(b.to_string());
                if commit || last.elapsed().as_millis() >= 100 {
                    last = Instant::now();
                    job["seq"] = json!(job["seq"].as_u64().unwrap() + 1);
                    job["state"] = json!(if commit { "committing" } else { "running" });
                    jobs.insert(jid.clone(), job.clone());
                    emit(&app, "fm:job-changed", job.clone());
                }
                Ok(())
            };
            let result = (|| -> R<(String, i64)> {
                progress(0, 0, false)?;
                let ctx = json!({"sessionId":session});
                if let Some(plan) = plan {
                    let st = s.inner.lock().unwrap();
                    let p = get_session(&st, &ctx)?;
                    let uid = p.apply(&plan, &jid, &mut progress)?;
                    tree(&app, p, "user");
                    return Ok((uid, p.rev()?));
                }
                let mut queue = VecDeque::from([node.clone()]);
                let mut n = 0;
                let mut seen = std::collections::HashSet::new();
                while let Some(uid) = queue.pop_front() {
                    if !seen.insert(uid.clone()) {
                        return err("CYCLE", "节点存在循环");
                    }
                    progress(n, 0, false)?;
                    let st = s.inner.lock().unwrap();
                    let p = get_session(&st, &ctx)?;
                    queue.extend(p.scan_one(&uid)?);
                    n += 1;
                }
                let st = s.inner.lock().unwrap();
                let p = get_session(&st, &ctx)?;
                tree(&app, p, "external");
                Ok((node, p.rev()?))
            })();
            let should_sync = result.is_err();
            let mut jobs = s.jobs.lock().unwrap();
            job["seq"] = json!(jobs[&jid]["seq"].as_u64().unwrap_or(0) + 1);
            match result {
                Ok((uid, rev)) => {
                    job["state"] = json!("succeeded");
                    job["resultNodeId"] = json!(uid);
                    job["revision"] = json!(rev);
                }
                Err(_) if jobs[&jid]["state"] == "cancelling" => job["state"] = json!("cancelled"),
                Err(e) => {
                    job["state"] = json!(if e.0 == "REPAIR_REQUIRED" {
                        "needsRepair"
                    } else {
                        "failed"
                    });
                    job["error"] = e.json();
                }
            }
            jobs.insert(jid, job.clone());
            drop(jobs);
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
    fn dispatch(&self, app: &AppHandle, st: &mut Inner, cmd: &str, d: &V) -> R<V> {
        match cmd {
            "appearance_get" | "appearance_set" => {
                return appearance(app, d, cmd == "appearance_set")
            }
            "sources_pick" => {
                let dialog = rfd::FileDialog::new();
                let many = d["multiple"].as_bool().ok_or_else(invalid)?;
                let selected = match (field(d, "kind")?, many) {
                    ("folder", false) => dialog.pick_folder().into_iter().collect(),
                    ("folder", true) => dialog.pick_folders().unwrap_or_default(),
                    ("file" | "any", false) => dialog.pick_file().into_iter().collect(),
                    ("file" | "any", true) => dialog.pick_files().unwrap_or_default(),
                    _ => return Err(invalid()),
                };
                if selected.len() > 100 {
                    return Err(invalid());
                }
                let sources = selected
                    .into_iter()
                    .map(|p| st.issue(p))
                    .collect::<R<Vec<_>>>()?;
                return Ok(json!({"sources":sources}));
            }
            "project_preview" => {
                let sid = field(d, "sourceId")?;
                let p = st.source(sid)?;
                let db = p.join(".filemind");
                let bind = !db.try_exists()?;
                let mut status = if bind { "new" } else { "ready" };
                if !bind {
                    normal(&db)?;
                    if rusqlite::Connection::open_with_flags(
                        &db,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                    )
                    .map_err(Fault::from)
                    .and_then(|db| validate(&db))
                    .is_err()
                    {
                        status = "foreign"
                    }
                }
                if bind && p.join(".filemind.json").exists() {
                    status = "foreign"
                }
                let preview = id();
                st.previews
                    .insert(preview.clone(), (sid.into(), bind, Instant::now()));
                let samples = fs::read_dir(&p)?
                    .filter_map(|e| name(&e.ok()?.path()).ok())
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
                let p = Project::open(&path, bind)?;
                let sid = p.session.clone();
                let watcher_service = self.clone();
                let handle = app.clone();
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                if let Ok(mut w) =
                    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                        if event.is_err()
                            || event.is_ok_and(|e| {
                                !matches!(e.kind, notify::EventKind::Access(_))
                                    && e.paths
                                        .iter()
                                        .any(|p| name(p).is_ok_and(|n| safe(&n).is_ok()))
                            })
                        {
                            let _ = tx.try_send(());
                        }
                    })
                {
                    if w.watch(&p.root, notify::RecursiveMode::Recursive).is_ok() {
                        st.watcher = Some(w);
                        std::thread::spawn(move || {
                            while rx.recv().is_ok() {
                                std::thread::sleep(Duration::from_millis(450));
                                while rx.try_recv().is_ok() {}
                                let st = watcher_service.inner.lock().unwrap();
                                if let Some(p) = st.project.as_ref().filter(|p| p.session == sid) {
                                    let _ = watcher_service.spawn(&handle, p, None, p.rid.clone());
                                } else {
                                    break;
                                }
                            }
                        });
                    }
                }
                let session = p.session.clone();
                self.spawn(app, &p, None, p.rid.clone())?;
                st.project = Some(p);
                return self.dispatch(app, st, "project_state", &json!({"sessionId":session}));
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
                    .values()
                    .filter(|v| active(v) && v["sessionId"] == p.session)
                    .map(|v| v["jobId"].clone())
                    .collect::<Vec<_>>();
                let issues =
                    p.db.query_row("SELECT count(*) FROM issues", [], |r| r.get::<_, usize>(0))?;
                Ok(
                    json!({"projectId":p.project_id,"sessionId":p.session,"readOnly":false,"revision":rev,"root":p.get(&p.rid)?,"activeJobIds":active_ids,"issueCount":issues}),
                )
            }
            "project_close" => {
                if self.jobs.lock().unwrap().values().any(active) {
                    return err("INDEX_BUSY", "请等待任务完成或先取消");
                }
                st.watcher = None;
                st.project = None;
                st.plans.clear();
                st.commits.clear();
                st.receipts.clear();
                self.jobs.lock().unwrap().clear();
                Ok(json!({"closed":true}))
            }
            "nodes_search" => p.page(d, true),
            "nodes_children" => {
                let uid = field(d, "nodeId")?;
                let node = p.get(uid)?;
                if node["kind"] == "directory"
                    && node["indexMode"] == "lazy"
                    && node["scan"] == "unscanned"
                {
                    self.spawn(app, p, None, uid.into())?;
                }
                p.page(d, false)
            }
            "issues_list" => {
                let mut q = p.db.prepare(
                    "SELECT id,node_id,part,reason,message FROM issues ORDER BY id LIMIT 500",
                )?;
                let list=q.query_map([],|r|Ok(json!({"issueId":r.get::<_,String>(0)?,"nodeId":r.get::<_,Option<String>>(1)?,"part":r.get::<_,String>(2)?,"reason":r.get::<_,String>(3)?,"message":r.get::<_,String>(4)?,"paths":[]})))?.collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(json!({"revision":rev,"items":list,"nextCursor":null}))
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
                if let Some(j) = st.commits.get(pid) {
                    return Ok(j.clone());
                }
                let plan = st
                    .plans
                    .get(pid)
                    .filter(|x| x.expires > Utc::now())
                    .ok_or_else(|| Fault("PLAN_EXPIRED", "计划已过期，请重试".into()))?;
                let j = self.spawn(app, p, Some(plan.clone()), String::new())?;
                st.commits.insert(pid.into(), j.clone());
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
            "sync_scan" => self.spawn(app, p, None, field(d, "nodeId")?.into()),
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
                        let mut v = json!({});
                        let t = p.db.unchecked_transaction()?;
                        match cmd {
                            "node_title" => {
                                let title = match field(d, "titleMode")? {
                                    "auto" => None,
                                    "custom" => Some(field(d, "title")?),
                                    _ => return Err(invalid()),
                                };
                                t.execute(
                                    "UPDATE nodes SET custom_title=? WHERE id=?",
                                    rusqlite::params![title, uid],
                                )?;
                            }
                            "node_collapse" => {
                                t.execute(
                                    "UPDATE nodes SET collapsed=? WHERE id=?",
                                    rusqlite::params![
                                        d["collapsed"].as_bool().ok_or_else(invalid)?,
                                        uid
                                    ],
                                )?;
                            }
                            _ => unreachable!(),
                        }
                        bump(&t, uid)?;
                        t.commit()?;
                        v["node"] = p.get(uid)?;
                        v["revision"] = json!(p.rev()?);
                        tree(app, p, "user");
                        Ok(v)
                    }
                    "content_read" => Ok(read(&p.path(uid)?)?.0),
                    "image_preview" => {
                        let edge = d["maxEdge"]
                            .as_u64()
                            .filter(|x| (32..=2048).contains(x))
                            .ok_or_else(invalid)? as u32;
                        let unsupported =
                            || Fault("UNSUPPORTED_CONTENT", "不能生成图片预览".into());
                        let path = p.path(uid)?;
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
                        let path = p.path(uid)?;
                        let clean = path
                            .to_string_lossy()
                            .trim_start_matches(r"\\?\")
                            .to_owned();
                        match field(d, "action")? {
                            "reveal" => {
                                std::process::Command::new("explorer.exe")
                                    .arg(format!("/select,{clean}"))
                                    .spawn()?;
                            }
                            "open" => match kind(&path) {
                                "url" => {
                                    let v = read(&path)?.0;
                                    open::that_detached(field(&v["content"], "url")?)?;
                                }
                                "file"
                                    if !matches!(
                                        path.extension().and_then(|x| x.to_str()),
                                        Some("pdf" | "csv")
                                    ) =>
                                {
                                    return err("FORBIDDEN", "该类型仅支持在资源管理器中定位")
                                }
                                _ => open::that_detached(clean)?,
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
    fn handle(&self, app: AppHandle, cmd: &str, request: V) -> Result<V, V> {
        let rid = &request["requestId"];
        let d = &request["data"];
        let fail = |error: Fault| json!({"requestId":rid,"apiVersion":1,"error":error.json()});
        let pass = |data: V| json!({"requestId":rid,"apiVersion":1,"data":data});
        if request["apiVersion"] != 1 {
            return Err(fail(Fault(
                "UNSUPPORTED_VERSION",
                "不支持的接口版本".into(),
            )));
        }
        let key = field(&request, "requestId").map_err(fail)?;
        if matches!(cmd, "job_get" | "job_cancel") {
            let mut jobs = self.jobs.lock().unwrap();
            let job = jobs
                .get_mut(field(d, "jobId").map_err(fail)?)
                .filter(|j| j["sessionId"] == d["sessionId"])
                .ok_or_else(|| fail(Fault("NOT_FOUND", "任务不存在".into())))?;
            if cmd == "job_cancel" && active(job) {
                if job["state"] == "committing" {
                    return Err(fail(Fault("TOO_LATE", "任务已进入提交阶段".into())));
                }
                job["state"] = json!("cancelling");
                job["seq"] = json!(job["seq"].as_u64().unwrap() + 1);
            }
            return Ok(pass(job.clone()));
        }
        let mut state = self.inner.lock().unwrap();
        if let Some((name, input, result)) = state.receipts.get(key) {
            if name == cmd && input == d {
                return result.clone();
            }
            return Err(fail(Fault("REQUEST_REUSED", "请求标识已使用".into())));
        }
        let result = self
            .dispatch(&app, &mut state, cmd, d)
            .map(pass)
            .map_err(fail);
        if matches!(
            cmd,
            "project_open"
                | "project_close"
                | "appearance_set"
                | "node_title"
                | "node_collapse"
                | "change_commit"
                | "content_write"
                | "sync_scan"
        ) {
            state
                .receipts
                .insert(key.into(), (cmd.into(), d.clone(), result.clone()));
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
  pub fn run(){
  let mut context=tauri::generate_context!();
  if let Some(dir)=std::env::var_os("FILEMIND_DATA_DIR"){
  context.config_mut().app.app_directories_override=Some(tauri::utils::config::AppDirectoriesOverride::Root(dir.into()));
  }
  tauri::Builder::default().manage(Service::default())
 .on_window_event(|window,event|{
 if let WindowEvent::DragDrop(DragDropEvent::Drop{paths,position})=event{
 let service=window.state::<Service>().inner().clone();
 let paths=paths.clone();let app=window.app_handle().clone();let position=*position;
 std::thread::spawn(move||{
 let mut st=service.inner.lock().unwrap();
 let sources=paths.into_iter().take(100).filter_map(|p|st.issue(p).ok()).collect::<Vec<_>>();
 emit(&app,"fm:sources-dropped",json!({"sources":sources,"position":{"x":position.x,"y":position.y}}));
 });
 }
 })
 .invoke_handler(tauri::generate_handler![$($name),+])
  .run(context).expect("failed to launch FileMind");
 }
 }
}
endpoints!(
    sources_pick,
    project_preview,
    project_open,
    project_state,
    project_close,
    nodes_children,
    nodes_search,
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
    appearance_get,
    appearance_set
);
