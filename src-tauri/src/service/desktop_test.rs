//! Standalone WebView2 acceptance test. Substitute native pickers and external launches.
use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::webview::PageLoadEvent;
pub struct Fixture(Mutex<VecDeque<PathBuf>>);
impl Fixture {
    pub fn next(&self) -> PathBuf {
        self.0.lock().unwrap().pop_front().unwrap()
    }
}
struct WatchFixture(PathBuf);

#[test]
#[ignore = "Windows desktop with WebView2, npm run build, --release --features custom-protocol"]
fn offline_window() {
    assert!(cfg!(feature = "custom-protocol"));
    let temp = tempfile::TempDir::new().unwrap();
    let mut paths = VecDeque::new();
    for (dirs, files) in [(0, 1000), (100, 900), (1000, 0)] {
        let root = temp.path().join(format!("case-{dirs}"));
        fs::create_dir(&root).unwrap();
        crate::scan::tests::populate(&root, dirs, files);
        paths.push_back(root);
    }
    let target = temp.path().join("canvas-test");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("parent.txt"), "parent").unwrap();
    // An old map with aliases and saved UI flags contrary to today's defaults.
    let initial_revision = {
        let p = Project::open(&target, true).unwrap();
        p.db.execute_batch(
            "UPDATE nodes SET custom_title=CASE WHEN parent_id IS NULL THEN '旧根标题' ELSE '旧文件标题' END,
                              collapsed=(parent_id IS NULL);",
        ).unwrap();
        p.rev().unwrap()
    };
    paths.push_back(target.clone());
    let source = temp.path().join("待整理.txt");
    fs::write(&source, "staged").unwrap();
    let folder = temp.path().join("待整理目录");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("child.txt"), "child").unwrap();
    paths.push_back(source.clone());
    paths.push_back(folder.clone());
    paths.push_back(source.clone()); // select the original again after reopening
    let watch_root = temp.path().join("watch-case");
    let watched = watch_root.join("已索引目录");
    fs::create_dir_all(&watched).unwrap();
    fs::write(watched.join("外部在线删.txt"), "online").unwrap();
    fs::write(watched.join("外部离线删.txt"), "offline").unwrap();
    fs::write(watched.join("外部保留.txt"), "keep").unwrap();
    paths.push_back(watch_root.clone());
    let groups = temp.path().join("batch-test");
    fs::create_dir_all(groups.join("副本位置")).unwrap();
    fs::create_dir(groups.join("移动位置")).unwrap();
    fs::write(groups.join("分组甲.txt"), b"first").unwrap();
    fs::write(groups.join("分组乙.txt"), b"second").unwrap();
    fs::write(groups.join("副本位置/分组甲.txt"), b"original").unwrap();
    paths.push_back(groups.clone());
    let mut context = tauri::generate_context!();
    configure_window(&mut context);
    context.config_mut().app.windows[0].visible = false;
    if !cfg!(feature = "portable") {
        context.config_mut().app.app_directories_override = Some(
            tauri::utils::config::AppDirectoriesOverride::Root(temp.path().join("profile")),
        );
    }
    let commands = handler();
    let open_count = AtomicUsize::new(0);
    let refresh_count = AtomicUsize::new(0);
    let list_count = AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let app = tauri::Builder::default()
        .any_thread()
        .manage(Service::default())
        .manage(Fixture(Mutex::new(paths)))
        .manage(WatchFixture(watch_root.clone()))
        .setup(|app| {
            show_main(app)?;
            if cfg!(feature = "portable") {
                let exe = std::env::current_exe()?;
                // Windows may return the same path with or without a verbatim prefix.
                assert_eq!(
                    fs::canonicalize(app.path().app_local_data_dir()?)?,
                    fs::canonicalize(exe.parent().unwrap().join(".filemind-data"))?
                );
            }
            Ok(())
        })
        .on_page_load(|webview, page| {
            if page.event() == PageLoadEvent::Finished {
                webview
                    .eval(include_str!("../../../tests/offline-window.js"))
                    .unwrap();
            }
        })
        .invoke_handler(move |invoke| {
            match invoke.message.command() {
                "sync_scan" => { refresh_count.fetch_add(1, Ordering::SeqCst); }
                "issues_list" => { list_count.fetch_add(1, Ordering::SeqCst); }
                "issue_ignore" => panic!("Directory status must not dismiss records"),
                "test_status_requests" => {
                    invoke.resolver.resolve(json!({
                        "refresh":refresh_count.load(Ordering::SeqCst),
                        "list":list_count.load(Ordering::SeqCst)
                    }));
                    return true;
                }
                _ => {}
            }
            if invoke.message.command() == "test_open_count" {
                invoke.resolver.resolve(open_count.load(Ordering::SeqCst));
                return true;
            }
            if invoke.message.command() == "node_open" {
                if let tauri::ipc::InvokeBody::Json(data) = invoke.message.payload() {
                    let request = &data["request"];
                    assert_eq!(request["data"]["action"], "open");
                    open_count.fetch_add(1, Ordering::SeqCst);
                    invoke.resolver.resolve(json!({
                        "requestId": request["requestId"], "apiVersion": 1, "data": {"launched": true}
                    }));
                    return true;
                }
            }
            if invoke.message.command() == "test_drop" {
                let app = invoke.message.webview().app_handle().clone();
                let fixture = app.state::<Fixture>();
                let service = app.state::<Service>();
                let mut st = service.inner.lock().unwrap();
                let sources = [
                    st.issue(fixture.next()).unwrap(),
                    st.issue(fixture.next()).unwrap(),
                ];
                emit(
                    &app,
                    "fm:sources-dropped",
                    json!({"sources":sources,"position":{"x":720,"y":260}}),
                );
                invoke.resolver.resolve(());
                return true;
            }
            if invoke.message.command() == "test_untouched" {
                let app = invoke.message.webview().app_handle().clone();
                let service = app.state::<Service>();
                let st = service.inner.lock().unwrap();
                let p = st.project.as_ref().unwrap();
                let count: i64 =
                    p.db.query_row("SELECT count(*) FROM nodes", [], |r| r.get(0))
                        .unwrap();
                invoke.resolver.resolve(
                    count == 2
                        && p.rev().unwrap() == initial_revision
                        && !p.root.join("待整理.txt").exists()
                        && !p.root.join("待整理目录").exists(),
                );
                return true;
            }
            if matches!(invoke.message.command(), "test_draft_exists" | "test_external_text_edit") {
                let app = invoke.message.webview().app_handle().clone();
                let service = app.state::<Service>();
                let st = service.inner.lock().unwrap();
                let p = st.project.as_ref().unwrap();
                assert!(p.root.ends_with("canvas-test"));
                if invoke.message.command() == "test_draft_exists" {
                    let dest = p.root.join("空白新建.txt");
                    invoke.resolver.resolve(
                        fs::read_to_string(dest).map(|text| text == "连线前写好的正文").unwrap_or(false),
                    );
                } else {
                    let dest = p.root.join("已重命名.txt");
                    assert_eq!(fs::read_to_string(&dest).unwrap(), "新建正文");
                    fs::write(dest, "外部修改").unwrap();
                    invoke.resolver.resolve(());
                }
                return true;
            }
            if invoke.message.command() == "test_park_missing" {
                let app = invoke.message.webview().app_handle().clone();
                let service = app.state::<Service>();
                let st = service.inner.lock().unwrap();
                let p = st.project.as_ref().unwrap();
                let file = p.root.join("外部移走.txt");
                fs::write(&file, "present").unwrap();
                let mut scan = Scan::start(p, &p.rid).unwrap();
                while !scan.done() {
                    scan.batch(p, false, |_| Ok(())).unwrap();
                }
                let parked = p.root.parent().unwrap().join("parked-missing.txt");
                fs::rename(&file, &parked).unwrap();
                let mut scan = Scan::start(p, &p.rid).unwrap();
                while !scan.done() {
                    scan.batch(p, false, |_| Ok(())).unwrap();
                }
                tree(&app, p, "external");
                invoke.resolver.resolve(());
                return true;
            }
            if invoke.message.command() == "test_finish_branch_scan" {
                // Reproduce a first-page snapshot lagging behind the scanner.
                // Finish a real listing before the WebView gets a tree refresh.
                let app = invoke.message.webview().app_handle().clone();
                let service = app.state::<Service>();
                let st = service.inner.lock().unwrap();
                let p = st.project.as_ref().unwrap();
                assert!(p.root.ends_with("watch-case"));
                let id: String = p.db.query_row(
                    "SELECT id FROM nodes WHERE name='已索引目录' AND parent_id=?",
                    [&p.rid], |r| r.get(0),
                ).unwrap();
                let before = p.get(&id).unwrap();
                p.db.execute("UPDATE nodes SET scan='unscanned' WHERE id=?", [&id]).unwrap();
                Scan::start(p, &id).unwrap().batch(p, true, |_| Ok(())).unwrap();
                let after = p.get(&id).unwrap();
                assert_eq!(after["scan"], "complete");
                assert_ne!(before["version"], after["version"]);
                invoke.resolver.resolve(());
                return true;
            }
            if invoke.message.command() == "test_external_fs" {
                let action = match invoke.message.payload() {
                    tauri::ipc::InvokeBody::Json(data) => {
                        data["action"].as_str().unwrap_or("").to_owned()
                    }
                    _ => String::new(),
                };
                let app = invoke.message.webview().app_handle().clone();
                let fixture = app.state::<WatchFixture>();
                let root = fixture.0.clone();
                let service = app.state::<Service>();
                let st = service.inner.lock().unwrap();
                let open = st
                    .project
                    .as_ref()
                    .is_some_and(|p| p.root == fs::canonicalize(&root).unwrap());
                match action.as_str() {
                    "remove-live" if open => {
                        fs::remove_file(root.join("已索引目录/外部在线删.txt")).unwrap();
                    }
                    "create-live" if open => {
                        fs::write(root.join("已索引目录/外部新建.txt"), "external-new").unwrap();
                    }
                    "remove-closed" if st.project.is_none() => {
                        fs::remove_file(root.join("已索引目录/外部离线删.txt")).unwrap();
                    }
                    _ => panic!("unexpected external fs action/state: {action}, open={open}"),
                }
                invoke.resolver.resolve(());
                return true;
            }
            if invoke.message.command() == "test_external_state" {
                let app = invoke.message.webview().app_handle().clone();
                let service = app.state::<Service>();
                let st = service.inner.lock().unwrap();
                let value = if let Some(p) = st.project.as_ref() {
                    let active_jobs = service
                        .jobs
                        .lock()
                        .unwrap()
                        .active
                        .values()
                        .filter(|j| active(j) && j["sessionId"] == p.session)
                        .count();
                    let mut stmt = p
                        .db
                        .prepare(
                            "SELECT n.name,n.state,n.index_mode,n.scan,
                              (SELECT count(*) FROM issues i WHERE i.node_id=n.id AND i.reason='missing')
                             FROM nodes n WHERE n.name IN ('已索引目录','外部在线删.txt','外部离线删.txt','外部保留.txt','外部新建.txt') ORDER BY n.name",
                        )
                        .unwrap();
                    let nodes = stmt
                        .query_map([], |r| {
                            Ok(json!({
                                "name": r.get::<_, String>(0)?,
                                "state": r.get::<_, String>(1)?,
                                "indexMode": r.get::<_, String>(2)?,
                                "scan": r.get::<_, String>(3)?,
                                "missingIssues": r.get::<_, i64>(4)?,
                            }))
                        })
                        .unwrap()
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .unwrap();
                    json!({
                        "open": true,
                        "sessionId": p.session,
                        "rootId": p.rid,
                        "activeJobs": active_jobs,
                        "issueCount": p.issue_counts().unwrap().0,
                        "nodes": nodes,
                    })
                } else {
                    json!({"open": false})
                };
                invoke.resolver.resolve(value);
                return true;
            }
            if invoke.message.command() == "test_result" {
                if let tauri::ipc::InvokeBody::Json(data) = invoke.message.payload() {
                    let _ = tx.send(data.clone());
                }
                let app = invoke.message.webview().app_handle().clone();
                invoke.resolver.resolve(());
                app.exit(0);
                return true;
            }
            commands(invoke)
        })
        .build(context)
        .unwrap();
    let handle = app.handle().clone();
    let (shutdown, timeout) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if timeout.recv_timeout(Duration::from_secs(60)).is_err() {
            handle.exit(1)
        }
    });
    let code = app.run_return(|_, _| {});
    let _ = shutdown.send(());
    let result = rx.try_recv().expect("no WebView2 report");
    eprintln!("WebView2: {result}");
    assert_eq!(code, 0);
    assert!(result["error"].is_null());
    assert_eq!(result["runs"].as_array().unwrap().len(), 6);
    assert_eq!(result["canvas"], "ok");
    assert_eq!(result["silentMissing"].as_bool(), Some(true));
    for key in [
        "directoryBody",
        "ordinaryDirectoryBody",
        "textSingleClick",
        "urlCard",
        "inlineText",
        "expandedText",
        "unlinkedText",
        "externalDelete",
        "externalCreate",
        "closedDeleteReopen",
        "retrySafety",
        "selectionTransfers",
        "smartLayout",
        "rightPan",
        "realNames",
        "directoryDescription",
        "searchPages",
        "markdown",
        "importConflict",
        "missingSummary",
    ] {
        assert_eq!(
            result[key].as_bool(),
            Some(true),
            "failed desktop check {key}"
        );
    }
    assert!(!watch_root.join("已索引目录/外部在线删.txt").exists());
    assert_eq!(fs::read(groups.join("副本位置/分组甲.txt")).unwrap(), b"original");
    assert_eq!(fs::read(groups.join("副本位置/分组甲 (2).txt")).unwrap(), b"first");
    assert_eq!(fs::read(groups.join("副本位置/分组乙.txt")).unwrap(), b"second");
    assert_eq!(fs::read(groups.join("移动位置/分组甲.txt")).unwrap(), b"first");
    assert_eq!(fs::read(groups.join("移动位置/分组乙.txt")).unwrap(), b"second");
    assert!(!groups.join("分组甲.txt").exists() && !groups.join("分组乙.txt").exists());
    assert_eq!(fs::read_to_string(watch_root.join("重试验证.txt")).unwrap(), "第二次保存");
    assert!(!watch_root.join("已索引目录/外部离线删.txt").exists());
    assert_eq!(
        fs::read_to_string(watch_root.join("已索引目录/外部新建.txt")).unwrap(),
        "external-new"
    );
    assert_eq!(
        fs::read_to_string(watch_root.join("已索引目录/外部保留.txt")).unwrap(),
        "keep"
    );
    assert_eq!(fs::read(target.join("待整理.txt")).unwrap(), b"staged");
    assert_eq!(fs::read(target.join("待整理 (2).txt")).unwrap(), b"staged");
    assert_eq!(fs::read_to_string(target.join("说明.md")).unwrap(), "# 更新后的文件说明");
    assert_eq!(fs::read(source).unwrap(), b"staged");
    assert_eq!(fs::read(folder.join("child.txt")).unwrap(), b"child");
    assert_eq!(
        fs::read(target.join("待整理目录/child.txt")).unwrap(),
        b"child"
    );
    assert!(target.join("parent.txt.files/右键新建.xlsx").is_file());
    assert_eq!(fs::read_to_string(target.join("parent.txt")).unwrap(), "父节点正文");
    assert_eq!(
        fs::read(target.join("parent.txt.files/连线移动.txt")).unwrap(),
        b""
    );
    assert_eq!(
        fs::read_dir(target.join("parent.txt.files"))
            .unwrap()
            .count(),
        2
    );
    assert_eq!(fs::read_to_string(target.join("空白新建.txt")).unwrap(), "连线前写好的正文");
    assert_eq!(
        fs::read_to_string(target.join("已重命名.txt")).unwrap(),
        "外部修改"
    );
    assert!(!target.join("外部移走.txt").exists());
    {
        let db = rusqlite::Connection::open_with_flags(
            target.join(".filemind"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let state: String = db
            .query_row(
                "SELECT state FROM nodes WHERE name='外部移走.txt'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "missing");
        let preserved: i64 = db.query_row(
            "SELECT count(*) FROM nodes WHERE
                (name='.' AND custom_title='旧根标题' AND collapsed=1)
                OR (name='parent.txt' AND custom_title='旧文件标题' AND collapsed=0)",
            [], |r| r.get(0),
        ).unwrap();
        assert_eq!(preserved, 2);
        let text: String = db.query_row(
            "SELECT description FROM directory_descriptions d JOIN nodes n ON n.id=d.node_id
             WHERE n.parent_id IS NULL AND n.file_key=d.directory_key",
            [], |r| r.get(0),
        ).unwrap();
        assert_eq!(text,"项目用途");
        let ignored: i64 = db
            .query_row("SELECT count(*) FROM issues WHERE ignored=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let missing: i64 = db
            .query_row("SELECT count(*) FROM issues WHERE reason='missing'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!((ignored, missing), (0, 1));
    }
    {
        let db = rusqlite::Connection::open_with_flags(
            watch_root.join(".filemind"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let missing_states: Vec<String> = db
            .prepare("SELECT state FROM nodes WHERE name IN ('外部在线删.txt','外部离线删.txt') ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(missing_states, ["missing", "missing"]);
        let created_state: String = db
            .query_row(
                "SELECT state FROM nodes WHERE name='外部新建.txt'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(created_state, "ok");
        let missing: i64 = db
            .query_row(
                "SELECT count(*) FROM issues i JOIN nodes n ON n.id=i.node_id WHERE n.name IN ('外部在线删.txt','外部离线删.txt') AND n.state='missing' AND i.reason='missing' AND i.ignored=0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(missing, 2);
    }
    assert!(!target.join("资料地址.url").exists());
    let bin = target.join(".filemind-recycle");
    if bin.exists() {
        let saved = fs::read_dir(bin)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("资料地址.url");
        assert!(fs::read_to_string(saved)
            .unwrap()
            .contains("https://example.com/"));
        eprintln!("verified recoverable project recycle bin item");
    }
    for run in result["runs"].as_array().unwrap() {
        assert!(run["ms"].as_f64().unwrap() < 3000.0);
    }
    for dirs in [0, 100, 1000] {
        let db = rusqlite::Connection::open_with_flags(
            temp.path().join(format!("case-{dirs}/.filemind")),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let count: i64 = db
            .query_row(
                "SELECT count(*) FROM nodes WHERE scan='complete' AND state='ok'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1001);
    }
}
