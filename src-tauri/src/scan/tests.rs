use super::*;
use serde_json::json;
use std::fs;
use tempfile::TempDir;

fn complete(p: &Project, mut scan: Scan) -> u64 {
    while !scan.done() {
        scan.batch(p, false, |_| Ok(())).unwrap();
    }
    scan.processed
}

#[test]
fn office_owner_lifecycle_never_creates_nodes_or_issues() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("测试.docx"), "document").unwrap();
    fs::write(root.join("~$笔记.txt"), "keep").unwrap();
    fs::create_dir(root.join("~$目录.docx")).unwrap();
    fs::write(root.join("~$测试.docx"), "lock").unwrap();
    let (p, scan) = Project::open_with_scan(root, true).unwrap();
    assert_eq!(complete(&p, scan), 3);
    let rev = p.rev().unwrap();
    let dirty = HashSet::from([p.root.clone()]);
    for name in ["~$测试.docx", "~$报告.XLSX", "~$演示.PptM", "~$旧版.doc"] {
        let owner = root.join(name);
        fs::write(&owner, "lock").unwrap();
        complete(&p, Scan::changes(&p, &dirty).unwrap());
        assert_eq!(p.rev().unwrap(), rev);
        assert_eq!(fs::read(&owner).unwrap(), b"lock");
        fs::remove_file(owner).unwrap();
        complete(&p, Scan::changes(&p, &dirty).unwrap());
        assert_eq!(p.rev().unwrap(), rev);
    }
    let names: i64 =
        p.db.query_row(
            "SELECT count(*) FROM nodes WHERE name IN ('测试.docx','~$笔记.txt','~$目录.docx')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(names, 3);
    let issues: i64 =
        p.db.query_row("SELECT count(*) FROM issues", [], |r| r.get(0))
            .unwrap();
    assert_eq!(issues, 0);
}

#[test]
fn old_owner_nodes_and_warnings_are_pruned_before_first_page() {
    let dir = TempDir::new().unwrap();
    let folder = dir.path().join("docs");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("~$打开.docx"), "lock").unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    p.db.execute_batch("
        DROP INDEX owner_file_candidates;
        UPDATE nodes SET index_mode='lazy' WHERE name='docs';
        INSERT INTO nodes(id,parent_id,name,name_key,kind,sort_key,state,scan)
        SELECT 'gone',id,'~$关闭.docx','~$关闭.DOCX','docx',1,'missing','complete' FROM nodes WHERE name='docs';
        INSERT INTO nodes(id,parent_id,name,name_key,kind,sort_key,state,scan)
        SELECT 'open',id,'~$打开.docx','~$打开.DOCX','docx',2,'ok','complete' FROM nodes WHERE name='docs';
        INSERT INTO issues(id,node_id,part,reason,message,paths_json) VALUES('warning','gone','self','missing','missing','[]');
        INSERT INTO issues(id,node_id,part,reason,message,paths_json) VALUES('orphan',NULL,'self','missing','stale','[]');
        INSERT INTO issues(id,node_id,part,reason,message,paths_json) VALUES('keep',NULL,'project','interrupted','keep','[]');
    ").unwrap();
    let rev = p.rev().unwrap();
    drop(p);
    for _ in 0..2 {
        let p = Project::open(dir.path(), false).unwrap();
        let counts: (i64, i64, String) =
            p.db.query_row(
                "SELECT (SELECT count(*) FROM nodes), count(*), min(id) FROM issues",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (2, 1, "keep".into()));
        assert_eq!(p.rev().unwrap(), rev + 1);
        assert_eq!(fs::read(folder.join("~$打开.docx")).unwrap(), b"lock");
    }
}

#[test]
fn second_open_is_rejected_until_the_first_handle_drops() {
    let dir = TempDir::new().unwrap();
    let first = Project::open(dir.path(), true).unwrap();
    assert!(matches!(
        Project::open(dir.path(), false),
        Err(Fault("INDEX_BUSY", _))
    ));
    drop(first);
    Project::open(dir.path(), false).unwrap();
}

#[test]
fn identity_and_partial_resume() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("目录")).unwrap();
    fs::write(root.join("目录/📁 一.txt"), "检查").unwrap();
    let (p, mut scan) = Project::open_with_scan(root, true).unwrap();
    assert!(!scan.done());
    let rev = p.rev().unwrap();
    let stopped = scan.batch(&p, false, |n| {
        if n >= 2 {
            err("IO_ERROR", "取消")
        } else {
            Ok(())
        }
    });
    assert!(stopped.is_err());
    assert_eq!(p.rev().unwrap(), rev);
    drop(p);
    let (p, scan) = Project::open_with_scan(root, false).unwrap();
    assert_eq!(complete(&p, scan), 2);
    let id: String =
        p.db.query_row("SELECT id FROM nodes WHERE kind='text'", [], |r| r.get(0))
            .unwrap();
    assert_eq!(fs::read_to_string(p.path(&id).unwrap()).unwrap(), "检查");
    fs::rename(root.join("目录"), root.join("新目录")).unwrap();
    complete(&p, Scan::start(&p, &p.rid).unwrap());
    assert!(p.path(&id).unwrap().ends_with("新目录/📁 一.txt"));
    let rev = p.rev().unwrap();
    complete(&p, Scan::start(&p, &p.rid).unwrap());
    assert_eq!(p.rev().unwrap(), rev);
}

fn measure(root: &Path, index: &Path, bind: bool, expected: Option<u64>) {
    let clock = Instant::now();
    let (p, scan) = Project::open_index(root, bind, index).unwrap();
    let first = p
        .page(&json!({"nodeId":p.rid,"limit":100,"cursor":null}), false)
        .unwrap();
    let _wire = serde_json::to_vec(&first).unwrap();
    let page = clock.elapsed();
    let processed = complete(&p, scan);
    let elapsed = clock.elapsed();
    let (count, companions, problem): (u64, u64, u64) =
        p.db.query_row(
            "SELECT count(*)-1,count(container),sum(scan!='complete' OR state!='ok') FROM nodes",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    eprintln!("bind={bind} page={page:?} full={elapsed:?} indexed={count} companions={companions} visited={processed} problems={problem}");
    assert_eq!(problem, 0);
    // A registered companion is enumerated on disk but has no separate node.
    assert_eq!(count + companions, processed);
    if let Some(expected) = expected {
        assert_eq!(processed, expected);
        assert!(
            elapsed < Duration::from_secs(3),
            "1000 entries took {elapsed:?}"
        );
    }
}

#[test]
#[ignore = "explicit performance gate on local Windows disk"]
fn thousand_entries() {
    for (dirs, files) in [(0, 1000), (100, 900), (1000, 0)] {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        populate(root, dirs, files);
        eprintln!("directories={dirs} files={files}");
        for bind in [true, false] {
            measure(root, &root.join(".filemind"), bind, Some(1000));
        }
    }
}
pub fn populate(root: &Path, dirs: usize, files: usize) {
    for i in 0..dirs {
        fs::create_dir(root.join(format!("目录{i}"))).unwrap();
    }
    for i in 0..files {
        let d = if dirs == 0 {
            root.to_owned()
        } else {
            root.join(format!("目录{}", i % dirs))
        };
        fs::write(d.join(format!("资料{i}.txt")), "离线测试").unwrap();
    }
}

#[test]
#[ignore = "set FILEMIND_BENCH_ROOT to read an existing tree with a separate scratch index"]
fn existing_tree() {
    let root = PathBuf::from(std::env::var_os("FILEMIND_BENCH_ROOT").unwrap());
    let temp = TempDir::new().unwrap();
    let index = temp.path().join("scratch.sqlite");
    for bind in [true, false] {
        measure(&root, &index, bind, None);
    }
    let source = root.join(".filemind");
    if source.is_file() {
        // The user may still have this project open. Take a consistent
        // snapshot without copying a database in the middle of a commit.
        let live = Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
        live.backup(rusqlite::MAIN_DB, &index, None).unwrap();
        drop(live);
        eprintln!("resuming copy of previous index");
        measure(&root, &index, false, None);
        let db = Connection::open_with_flags(&index, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
        let issues: i64 = db
            .query_row("SELECT count(*) FROM issues", [], |r| r.get(0))
            .unwrap();
        let integrity: String = db
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        eprintln!("resumed snapshot issues={issues}, integrity={integrity}");
        assert_eq!(integrity, "ok");
    }
}

#[test]
fn watcher_skips_unchanged_siblings_and_indexes_new_subtrees() {
    let dir = TempDir::new().unwrap();
    for name in ["a", "b"] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("old.txt"), "test").unwrap();
    }
    let (p, scan) = Project::open_with_scan(dir.path(), true).unwrap();
    assert_eq!(complete(&p, scan), 4);
    let a = p.root.join("a");
    fs::rename(a.join("old.txt"), a.join("renamed.txt")).unwrap();
    fs::create_dir(a.join("new")).unwrap();
    fs::write(a.join("new/item.txt"), "test").unwrap();
    let scan = Scan::changes(&p, &HashSet::from([a])).unwrap();
    assert_eq!(complete(&p, scan), 3);
    let names: i64 =
        p.db.query_row(
            "SELECT count(*) FROM nodes WHERE name IN ('renamed.txt','item.txt')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(names, 2);
}

#[test]
fn search_paths_distinguish_duplicate_names_across_pages_and_follow_disk_names() {
    let dir = TempDir::new().unwrap();
    for folder in ["docs", "Agent-Notice/docs", "repo/docs"] {
        fs::create_dir_all(dir.path().join(folder)).unwrap();
    }
    fs::write(dir.path().join("repo/docs/笔记.txt"), b"note").unwrap();
    let (p, scan) = Project::open_with_scan(dir.path(), true).unwrap();
    complete(&p, scan);
    p.db.execute("UPDATE nodes SET custom_title='工作区' WHERE name='repo'", []).unwrap();
    p.db.execute("UPDATE nodes SET custom_title='自定义名称' WHERE name='笔记.txt'", []).unwrap();
    let mut request = json!({"query":"docs","limit":2,"cursor":null});
    let mut paths = Vec::new();
    loop {
        let page = p.page(&request, true).unwrap();
        for item in page["items"].as_array().unwrap() {
            let path = item["relativePath"].as_str().unwrap();
            assert_eq!(item["title"], "docs");
            assert_eq!(
                p.path(item["nodeId"].as_str().unwrap()).unwrap(),
                fs::canonicalize(p.root.join(path)).unwrap()
            );
            paths.push(path.to_owned());
        }
        request["cursor"] = page["nextCursor"].clone();
        if request["cursor"].is_null() { break; }
    }
    paths.sort();
    let native = |path: &str| path.replace('/', std::path::MAIN_SEPARATOR_STR);
    assert_eq!(paths, ["./docs", "Agent-Notice/docs", "repo/docs"].map(native));
    let query = json!({"query":"自定义名称","limit":10,"cursor":null});
    assert_eq!(p.page(&query, true).unwrap()["items"], json!([]));
    let query = json!({"query":"笔记.TXT","limit":10,"cursor":null});
    assert_eq!(p.page(&query, true).unwrap()["items"][0]["relativePath"], native("repo/docs/笔记.txt"));
    fs::rename(p.root.join("repo"), p.root.join("新目录")).unwrap();
    complete(&p, Scan::changes(&p, &HashSet::from([p.root.clone()])).unwrap());
    assert_eq!(p.page(&query, true).unwrap()["items"][0]["relativePath"], native("新目录/docs/笔记.txt"));
    let children = p.page(&json!({"nodeId":p.rid,"cursor":null,"limit":100}), false).unwrap();
    assert!(children["items"][0].get("relativePath").is_none());
}

#[test]
fn same_name_replacement_never_rebinds_directories_or_ambiguous_renames() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("project");
    fs::create_dir_all(root.join("folder")).unwrap();
    fs::write(root.join("folder/child.txt"), "keep").unwrap();
    fs::write(root.join("old.txt"), "original").unwrap();
    fs::write(root.join("file.pdf"), b"file").unwrap();
    let (p, scan) = Project::open_with_scan(&root, true).unwrap();
    complete(&p, scan);
    fs::rename(root.join("folder"), dir.path().join("parked")).unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    fs::rename(root.join("old.txt"), root.join("moved.txt")).unwrap();
    fs::write(root.join("old.txt"), "different").unwrap();
    fs::remove_file(root.join("file.pdf")).unwrap();
    fs::create_dir(root.join("file.pdf")).unwrap();
    complete(&p, Scan::changes(&p, &HashSet::from([p.root.clone()])).unwrap());
    let conflicts: i64 = p.db.query_row(
        "SELECT count(*) FROM nodes n JOIN issues i ON n.id=i.node_id
         WHERE n.name IN ('folder','old.txt','file.pdf') AND n.state='conflict'
           AND i.reason='replaced' AND i.part='self'", [], |r| r.get(0),
    ).unwrap();
    assert_eq!(conflicts, 3);
    assert_eq!(fs::read(root.join("moved.txt")).unwrap(), b"original");
    assert_eq!(fs::read(dir.path().join("parked/child.txt")).unwrap(), b"keep");
}

#[test]
fn partial_listing_distinguishes_an_unreadable_entry_from_an_unrelated_deletion() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("unreadable.txt"), "keep").unwrap();
    fs::write(dir.path().join("removed.txt"), "gone").unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    fs::remove_file(dir.path().join("removed.txt")).unwrap();
    let mut scan = Scan::start(&p, &p.rid).unwrap();
    let task = scan.pending.pop().unwrap();
    let listing = Listing { incomplete: true, entries: Vec::new() };
    reconcile(&p.db, task, listing, &mut scan.pending).unwrap();
    let page = p.page(&json!({"nodeId":p.rid,"limit":10,"cursor":null}), false).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["name"], "unreadable.txt");
    assert_eq!(page["items"][0]["state"], "inaccessible");
}

#[test]
fn offline_deletions_are_filtered_before_first_page_count_and_pagination() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        fs::write(root.join(name), "test").unwrap();
    }
    drop(Project::open(root, true).unwrap());
    for name in ["a.txt", "c.txt"] {
        fs::remove_file(root.join(name)).unwrap();
    }
    let (p, scan) = Project::open_with_scan(root, false).unwrap();
    assert!(scan.done());
    assert_eq!(p.get(&p.rid).unwrap()["childCount"], 2);
    assert_eq!(p.issue_counts().unwrap(), (0, 2));
    assert!(page_issue_ids(&p).is_empty());
    for search in [true, false] {
        let mut request = json!({"nodeId":p.rid,"query":".txt","limit":1,"cursor":null});
        let first = p.page(&request, search).unwrap();
        if search {
            assert_eq!(first["coverage"]["issues"], 0);
        }
        assert_eq!(first["items"][0]["name"], "b.txt");
        request["cursor"] = first["nextCursor"].clone();
        let second = p.page(&request, search).unwrap();
        assert_eq!(second["items"][0]["name"], "d.txt");
        assert!(second["nextCursor"].is_null());
    }
}

#[test]
fn removed_branch_hides_descendants_and_restoring_it_rechecks_its_contents() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("root");
    let branch = root.join("docs");
    let parked = dir.path().join("parked");
    fs::create_dir_all(branch.join("nested")).unwrap();
    fs::write(branch.join("nested/gone.txt"), "before").unwrap();
    let (p, scan) = Project::open_with_scan(&root, true).unwrap();
    complete(&p, scan);
    let find = |name: &str| -> String {
        p.db.query_row("SELECT id FROM nodes WHERE name=?", [name], |r| r.get(0)).unwrap()
    };
    let nested = find("nested");
    let gone = find("gone.txt");
    fs::rename(&branch, &parked).unwrap();
    let rev = p.rev().unwrap();
    assert!(matches!(p.open_path(&gone), Err(Fault("NOT_FOUND", _))));
    assert!(p.rev().unwrap() > rev);
    assert_eq!(p.issue_counts().unwrap(), (0, 1));
    assert!(page_issue_ids(&p).is_empty());
    assert_eq!(p.get(&p.rid).unwrap()["childCount"], 0);
    let request = json!({"nodeId":nested,"query":".txt","limit":100,"cursor":null});
    for search in [false, true] {
        assert_eq!(p.page(&request, search).unwrap()["items"], json!([]));
    }
    fs::remove_file(parked.join("nested/gone.txt")).unwrap();
    fs::write(parked.join("nested/new.txt"), "after").unwrap();
    fs::rename(&parked, &branch).unwrap();
    complete(&p, Scan::changes(&p, &HashSet::from([p.root.clone()])).unwrap());
    for search in [false, true] {
        let page = p.page(&request, search).unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["name"], "new.txt");
    }
    assert_eq!(p.get(&gone).unwrap()["state"], "missing");
}

#[test]
fn missing_companion_hides_children_but_not_the_existing_document() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("main.txt"), "main").unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    let companion = p.root.join("notes");
    fs::create_dir(&companion).unwrap();
    fs::write(companion.join("child.txt"), "child").unwrap();
    p.db.execute("UPDATE nodes SET container='notes',container_key='NOTES',container_file_key=? WHERE name='main.txt'",
        [key(&companion).unwrap()]).unwrap();
    complete(&p, Scan::start(&p, &p.rid).unwrap());
    let request = json!({"nodeId":p.rid,"query":".txt","limit":100,"cursor":null});
    assert_eq!(p.page(&request, true).unwrap()["items"].as_array().unwrap().len(), 2);
    let child = p.page(&json!({"query":"child","limit":10,"cursor":null}), true).unwrap();
    assert_eq!(child["items"][0]["relativePath"], ["notes", "child.txt"].join(std::path::MAIN_SEPARATOR_STR));
    fs::remove_dir_all(&companion).unwrap();
    complete(&p, Scan::changes(&p, &HashSet::from([p.root.clone()])).unwrap());
    assert_eq!(p.issue_counts().unwrap(), (0, 1));
    assert!(page_issue_ids(&p).is_empty());
    assert_eq!(p.get(&p.rid).unwrap()["childCount"], 1);
    for search in [false, true] {
        let page = p.page(&request, search).unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["name"], "main.txt");
        assert_eq!(page["items"][0]["childCount"], 0);
    }
}

#[test]
fn branch_recheck_clears_only_resolved_issues_in_indexed_lazy_descendants() {
    let dir = TempDir::new().unwrap();
    let branch = dir.path().join("branch");
    let nested = branch.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("restored.txt"), "present").unwrap();
    fs::write(nested.join("missing.txt"), "present").unwrap();
    fs::create_dir(dir.path().join("outside")).unwrap();
    fs::write(dir.path().join("outside/outside.txt"), "present").unwrap();
    let (p, scan) = Project::open_with_scan(dir.path(), true).unwrap();
    complete(&p, scan);
    p.db.execute_batch("
        UPDATE nodes SET index_mode='lazy' WHERE name IN ('branch','nested');
        UPDATE nodes SET state='missing' WHERE name IN ('restored.txt','missing.txt','outside.txt');
        INSERT INTO issues(id,node_id,part,reason,message,paths_json) SELECT 'restored',id,'self','missing','restored','[]' FROM nodes WHERE name='restored.txt';
        INSERT INTO issues(id,node_id,part,reason,message,paths_json) SELECT 'missing',id,'self','missing','missing','[]' FROM nodes WHERE name='missing.txt';
        INSERT INTO issues(id,node_id,part,reason,message,paths_json) SELECT 'outside',id,'self','missing','outside','[]' FROM nodes WHERE name='outside.txt';
    ").unwrap();
    fs::remove_file(nested.join("missing.txt")).unwrap();
    let uid: String = p
        .db.query_row("SELECT id FROM nodes WHERE name='branch'", [], |r| r.get(0))
        .unwrap();

    complete(&p, Scan::refresh(&p, &uid).unwrap());
    complete(&p, Scan::refresh(&p, &uid).unwrap());

    let issues: Vec<String> = p
        .db.prepare("SELECT id FROM issues ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(issues, ["missing", "outside"]);
    let states: Vec<(String, String)> = p
        .db.prepare("SELECT name,state FROM nodes WHERE name IN ('restored.txt','missing.txt','outside.txt') ORDER BY name")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        states,
        [
            ("missing.txt".into(), "missing".into()),
            ("outside.txt".into(), "missing".into()),
            ("restored.txt".into(), "ok".into()),
        ]
    );
}

#[test]
fn reopening_shows_only_the_root_and_its_direct_children() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("first/second")).unwrap();
    fs::write(root.join("first/second/note.txt"), "content").unwrap();
    let (project, scan) = Project::open_with_scan(root, true).unwrap();
    complete(&project, scan);
    // Deliberately invert v1's saved flags. Never reset them on disk.
    project.db.execute("UPDATE nodes SET collapsed=(parent_id IS NULL)", []).unwrap();
    let rev = project.rev().unwrap();
    let versions = |p: &Project| p.db.query_row(
        "SELECT sum(version) FROM nodes", [], |r| r.get::<_, i64>(0)
    ).unwrap();
    let before = versions(&project);
    let first = project.page(&json!({"nodeId":project.rid,"cursor":null,"limit":100}), false).unwrap()["items"][0].clone();
    project.collapse(&first, false).unwrap();
    project.collapse(&project.get(&project.rid).unwrap(), true).unwrap();
    assert_eq!(project.get(&project.rid).unwrap()["collapsed"], true);
    assert_eq!(project.get(first["nodeId"].as_str().unwrap()).unwrap()["collapsed"], false);
    assert_eq!(project.rev().unwrap(), rev);
    assert_eq!(versions(&project), before);
    drop(project);

    let (project, scan) = Project::open_with_scan(root, false).unwrap();
    let root_collapsed: bool = project
        .db
        .query_row("SELECT collapsed FROM nodes WHERE id=?", [&project.rid], |row| {
            row.get(0)
        })
        .unwrap();
    let expanded_descendants: i64 = project
        .db
        .query_row(
            "SELECT count(*) FROM nodes WHERE id<>? AND collapsed=0",
            [&project.rid],
            |row| row.get(0),
        )
        .unwrap();
    assert!(root_collapsed);
    assert_eq!(expanded_descendants, 3);
    assert_eq!(project.get(&project.rid).unwrap()["collapsed"], false);
    let page = project.page(&json!({"nodeId":project.rid,"cursor":null,"limit":100}), false).unwrap();
    assert_eq!(page["items"][0]["collapsed"], true);
    complete(&project, scan);
    assert_eq!(project.rev().unwrap(), rev);
    assert_eq!(versions(&project), before);
    let first: String = project
        .db
        .query_row(
            "SELECT name FROM nodes WHERE parent_id=?",
            [&project.rid],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(first, "first");
}

fn page_issue_ids(p: &Project) -> Vec<String> {
    let page = p
        .issues_page(&json!({"cursor":null,"limit":100}))
        .unwrap();
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["issueId"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn missing_is_one_silent_record_until_the_file_reappears() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    let tracked = root.join("高数.pdf");
    fs::write(&tracked, b"pdf").unwrap();
    let (p, scan) = Project::open_with_scan(&root, true).unwrap();
    complete(&p, scan);
    let uid: String = p
        .db
        .query_row("SELECT id FROM nodes WHERE name='高数.pdf'", [], |r| r.get(0))
        .unwrap();
    let node_count: i64 = p
        .db
        .query_row("SELECT count(*) FROM nodes", [], |r| r.get(0))
        .unwrap();

    let parked = dir.path().join("parked.pdf");
    fs::rename(&tracked, &parked).unwrap();
    complete(&p, Scan::start(&p, &p.rid).unwrap());
    assert_eq!(p.issue_counts().unwrap(), (0, 1));
    assert_eq!(p.get(&uid).unwrap()["state"], "missing");
    let issue_id: String = p.db.query_row(
        "SELECT id FROM issues WHERE node_id=? AND reason='missing' AND ignored=0",
        [&uid], |r| r.get(0)
    ).unwrap();
    let before_rev = p.rev().unwrap();
    assert!(page_issue_ids(&p).is_empty());
    assert_eq!(p.get(&uid).unwrap()["state"], "missing");
    assert_eq!(
        p.db.query_row("SELECT count(*) FROM issues", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );

    for _ in 0..2 {
        complete(&p, Scan::start(&p, &p.rid).unwrap());
        assert_eq!(p.issue_counts().unwrap(), (0, 1));
        assert_eq!(p.rev().unwrap(), before_rev);
        assert!(page_issue_ids(&p).is_empty());
        assert_eq!(p.get(&uid).unwrap()["state"], "missing");
    }

    drop(p);
    let (p, scan) = Project::open_with_scan(&root, false).unwrap();
    complete(&p, scan);
    assert_eq!(p.issue_counts().unwrap(), (0, 1));
    assert!(page_issue_ids(&p).is_empty());
    assert_eq!(
        p.db.query_row(
            "SELECT ignored FROM issues WHERE id=?",
            [&issue_id],
            |r| r.get::<_, bool>(0)
        ).unwrap(),
        false
    );
    assert!(matches!(
        p.ignore_issue("does-not-exist"),
        Err(Fault("NOT_FOUND", _))
    ));
    assert!(matches!(p.ignore_issue("  "), Err(Fault("INVALID_ARGUMENT", _))));

    fs::rename(&parked, &tracked).unwrap();
    complete(&p, Scan::start(&p, &p.rid).unwrap());
    assert_eq!(
        p.db.query_row("SELECT count(*) FROM issues", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(p.get(&uid).unwrap()["state"], "ok");
    assert!(page_issue_ids(&p).is_empty());

    fs::rename(&tracked, &parked).unwrap();
    complete(&p, Scan::start(&p, &p.rid).unwrap());
    assert_eq!(p.issue_counts().unwrap(), (0, 1));
    assert!(page_issue_ids(&p).is_empty());
    assert_eq!(p.get(&uid).unwrap()["state"], "missing");
    assert_eq!(
        p.db.query_row("SELECT count(*) FROM nodes", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        node_count
    );
}

#[test]
fn missing_paths_are_read_only_paged_and_use_the_real_companion_name() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("article.txt"), "body").unwrap();
    let p = Project::open(root, true).unwrap();
    let notes = p.root.join("notes");
    fs::create_dir(&notes).unwrap();
    for name in ["first.txt", "other.txt"] {
        fs::write(notes.join(name), "text").unwrap();
    }
    p.db.execute("UPDATE nodes SET container='notes',container_key=?,container_file_key=? WHERE name='article.txt'",
        params![name_key("notes"), key(&notes).unwrap()]).unwrap();
    complete(&p, Scan::start(&p, &p.rid).unwrap());
    for name in ["first.txt", "other.txt"] {
        fs::remove_file(notes.join(name)).unwrap();
    }
    complete(&p, Scan::start(&p, &p.rid).unwrap());
    let revision = p.rev().unwrap();
    let mut q = json!({"filter":"missing","limit":1,"cursor":null});
    let first = p.issues_page(&q).unwrap();
    q["cursor"] = first["nextCursor"].clone();
    assert!(q["cursor"].is_string());
    let second = p.issues_page(&q).unwrap();
    assert!(second["nextCursor"].is_null());
    let mut paths = [&first, &second].map(|page| page["items"][0]["paths"][0].as_str().unwrap());
    paths.sort();
    assert_eq!(paths, ["first.txt", "other.txt"].map(|n| format!("notes{}{n}", std::path::MAIN_SEPARATOR)));
    assert_eq!(p.issue_counts().unwrap(), (0, 2));
    assert_eq!(p.rev().unwrap(), revision);
    assert!(!notes.join("first.txt").exists());
    let mut other = q.clone();
    other["filter"] = json!("active");
    assert!(matches!(p.issues_page(&other), Err(Fault("CURSOR_STALE", _))));
    other["filter"] = json!("all");
    assert!(matches!(p.issues_page(&other), Err(Fault("INVALID_ARGUMENT", _))));
    fs::write(notes.join("first.txt"), "new").unwrap();
    complete(&p, Scan::start(&p, &p.rid).unwrap());
    assert!(matches!(p.issues_page(&q), Err(Fault("CURSOR_STALE", _))));
    assert_eq!(p.issue_counts().unwrap(), (0, 1));
}

#[test]
fn issues_page_filters_ignored_project_and_node_rows_and_rejects_old_cursors() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.txt"), "a").unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    p.db.execute_batch("
        INSERT INTO issues(id,node_id,part,reason,message,paths_json)
            SELECT '0-missing',id,'self','missing','missing','[]' FROM nodes WHERE name='a.txt';
        INSERT INTO issues(id,node_id,part,reason,message,paths_json)
            SELECT 'a-node',id,'container','inaccessible','a','[]' FROM nodes WHERE name='a.txt';
        INSERT INTO issues(id,node_id,part,reason,message,paths_json)
            VALUES('b-project',NULL,'project','interrupted','b','[]');
    ").unwrap();

    let first = p.issues_page(&json!({"cursor":null,"limit":1})).unwrap();
    assert_eq!(p.issue_counts().unwrap(), (2, 1));
    let search = p.page(&json!({"query":"a","cursor":null,"limit":10}), true).unwrap();
    assert_eq!(search["coverage"]["issues"], 2);
    assert_eq!(first["items"][0]["issueId"], "a-node");
    let cursor = first["nextCursor"].as_str().unwrap().to_owned();

    p.ignore_issue("a-node").unwrap();
    assert_eq!(p.issue_counts().unwrap(), (1, 1));
    assert_eq!(page_issue_ids(&p), ["b-project"]);
    assert!(matches!(
        p.issues_page(&json!({"cursor":cursor,"limit":1})),
        Err(Fault("CURSOR_STALE", _))
    ));

    p.ignore_issue("b-project").unwrap();
    assert_eq!(p.issue_counts().unwrap(), (0, 1));
    assert!(page_issue_ids(&p).is_empty());
}

#[test]
fn legacy_missing_records_are_silent_without_setting_ignored() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.txt"), "a").unwrap();
    let (p, scan) = Project::open_with_scan(dir.path(), true).unwrap();
    complete(&p, scan);
    drop(p);
    fs::remove_file(dir.path().join("a.txt")).unwrap();

    let db = Connection::open(dir.path().join(".filemind")).unwrap();
    db.execute_batch("ALTER TABLE issues DROP COLUMN ignored;").unwrap();
    let has_ignored: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('issues') WHERE name='ignored')",
        [],
        |r| r.get(0),
    ).unwrap();
    assert!(!has_ignored);
    db.execute(
        "INSERT INTO issues(id,node_id,part,reason,message,paths_json)
         SELECT 'legacy-issue',id,'self','missing','old','[]' FROM nodes WHERE name='a.txt'",
        [],
    ).unwrap();
    drop(db);

    let (p, scan) = Project::open_with_scan(dir.path(), false).unwrap();
    complete(&p, scan);
    assert_eq!(
        p.db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(),
        1
    );
    assert_eq!(p.issue_counts().unwrap(), (0, 1));
    assert!(page_issue_ids(&p).is_empty());
    assert_eq!(
        p.db.query_row(
            "SELECT ignored FROM issues WHERE id='legacy-issue'",
            [],
            |r| r.get::<_, bool>(0)
        ).unwrap(),
        false
    );
    assert!(p.db.execute("UPDATE issues SET ignored=2", []).is_err());

    // An old client may already have dismissed this item.
    p.db.execute("UPDATE issues SET ignored=1 WHERE id='legacy-issue'", []).unwrap();
    drop(p);
    let (reopened, scan) = Project::open_with_scan(dir.path(), false).unwrap();
    complete(&reopened, scan);
    assert_eq!(reopened.issue_counts().unwrap(), (0, 1));
    assert_eq!(reopened.issues_page(&json!({"cursor":null,"limit":100})).unwrap()["items"].as_array().unwrap().len(), 0);
}
