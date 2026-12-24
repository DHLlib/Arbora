use super::*;
use tempfile::TempDir;

fn open(root: &Path, bind: bool) -> Project {
    let (p, mut scan) = Project::open_with_scan(root, bind).unwrap();
    while !scan.done() {
        scan.batch(&p, false, |_| Ok(())).unwrap();
    }
    p
}
fn find(p: &Project, n: &str) -> String {
    p.db.query_row("SELECT id FROM nodes WHERE name=?", [n], |r| r.get(0))
        .unwrap()
}
fn request(p: &Project, uid: &str, text: &str) -> V {
    json!({"description":text, "expectedVersion":p.get(uid).unwrap()["version"], "confirmUpgrade":true})
}
fn apply(p: &Project, d: V) -> String {
    let plan = p.plan(&d, None).unwrap();
    p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap()
}

#[test]
fn description_upgrade_needs_consent_and_rolls_back_on_failure() {
    let root = TempDir::new().unwrap();
    let p = open(root.path(), true);
    let r = &p.rid;
    let rev = p.rev().unwrap();
    assert_eq!(p.directory_info(r).unwrap()["needsUpgrade"], true);
    p.describe_directory(r, &request(&p, r, "   ")).unwrap();
    assert!(!p.has_descriptions().unwrap());
    let mut d = request(&p, r, "笔记\n收集箱");
    d["confirmUpgrade"] = json!(false);
    assert!(matches!(
        p.describe_directory(r, &d),
        Err(Fault("FORBIDDEN", _))
    ));
    d["confirmUpgrade"] = json!(true);
    p.db.execute_batch(
        "CREATE TRIGGER fail_save BEFORE UPDATE ON project BEGIN SELECT RAISE(ABORT,'fail'); END;",
    )
    .unwrap();
    assert!(p.describe_directory(r, &d).is_err());
    assert_eq!(p.rev().unwrap(), rev);
    assert!(!p.has_descriptions().unwrap());
    assert!(p
        .db
        .prepare("SELECT * FROM directory_descriptions")
        .is_err());
    p.db.execute_batch("DROP TRIGGER fail_save").unwrap();
    p.describe_directory(r, &d).unwrap();
    assert_eq!(p.rev().unwrap(), rev + 1);
    assert!(matches!(
        p.describe_directory(r, &d),
        Err(Fault("STALE_VERSION", _))
    ));
    p.describe_directory(r, &request(&p, r, "笔记\n收集箱"))
        .unwrap();
    assert_eq!(p.rev().unwrap(), rev + 1);
    assert!(p
        .describe_directory(r, &request(&p, r, &"字".repeat(4097)))
        .is_err());
    drop(p);
    let p = open(root.path(), false);
    let r = &p.rid;
    assert_eq!(p.directory_info(r).unwrap()["description"], "笔记\n收集箱");
    p.describe_directory(r, &request(&p, r, "")).unwrap();
    assert_eq!(p.directory_info(r).unwrap()["description"], "");
    assert!(p.has_descriptions().unwrap());
    p.db.execute_batch("PRAGMA user_version=3").unwrap();
    assert!(validate(&p.db).is_err());
}

#[test]
fn description_follows_its_folder_through_attach_move_and_reopen() {
    let root = TempDir::new().unwrap();
    fs::create_dir(root.path().join("资料")).unwrap();
    fs::create_dir(root.path().join("新位置")).unwrap();
    fs::write(root.path().join("文档.txt"), "body").unwrap();
    fs::write(root.path().join("资料/note.txt"), "note").unwrap();
    let p = open(root.path(), true);
    let doc = find(&p, "文档.txt");
    let folder = find(&p, "资料");
    let parent = find(&p, "新位置");
    assert!(p.directory_info(&doc).is_err());
    p.describe_directory(&folder, &request(&p, &folder, "参考材料"))
        .unwrap();
    let attach = json!({"op":"attach","nodeId":doc,"directoryId":folder});
    let plan = p.plan(&attach, None).unwrap();
    p.db.execute_batch("CREATE TRIGGER fail_transfer BEFORE UPDATE ON directory_descriptions BEGIN SELECT RAISE(ABORT,'fail'); END;").unwrap();
    assert!(p.apply(&plan, &id(), |_, _, _| Ok(())).is_err());
    assert_eq!(
        p.directory_info(&folder).unwrap()["description"],
        "参考材料"
    );
    assert!(p.get(&doc).unwrap()["container"].is_null());
    p.db.execute_batch("DROP TRIGGER fail_transfer").unwrap();
    apply(&p, attach);
    assert_eq!(p.directory_info(&doc).unwrap()["description"], "参考材料");
    assert!(p.get(&folder).is_err());
    apply(
        &p,
        json!({"op":"move","nodeId":doc,"parentId":parent,"beforeId":null,"conflict":"fail"}),
    );
    drop(p);
    let p = open(root.path(), false);
    assert_eq!(p.directory_info(&doc).unwrap()["description"], "参考材料");
    assert_eq!(
        fs::read(root.path().join("新位置/资料/note.txt")).unwrap(),
        b"note"
    );
    assert_eq!(
        fs::read(root.path().join("新位置/文档.txt")).unwrap(),
        b"body"
    );
    p.describe_directory(&doc, &request(&p, &doc, "另存说明"))
        .unwrap();
    assert_eq!(p.directory_info(&parent).unwrap()["description"], "");
}

#[test]
fn copied_map_and_unrelated_same_name_folder_never_inherit_description() {
    let root = TempDir::new().unwrap();
    fs::create_dir(root.path().join("folder")).unwrap();
    let p = open(root.path(), true);
    let folder = find(&p, "folder");
    p.describe_directory(&folder, &request(&p, &folder, "原目录"))
        .unwrap();
    let copied = TempDir::new().unwrap();
    fs::create_dir(copied.path().join("folder")).unwrap();
    fs::copy(
        root.path().join(".filemind"),
        copied.path().join(".filemind"),
    )
    .unwrap();
    let copy = open(copied.path(), false);
    let previous = copy.directory_info(&folder).unwrap();
    assert_eq!(previous["description"], "");
    assert_eq!(previous["previousDescription"], "原目录");
    assert!(copy
        .describe_directory(&folder, &request(&copy, &folder, "替换"))
        .is_err());
    apply(
        &copy,
        json!({"op":"rename","nodeId":folder,"newName":"renamed",
               "title":{"titleMode":"auto"},"conflict":"fail"}),
    );
    let renamed = copy.directory_info(&folder).unwrap();
    assert_eq!(renamed["description"], "");
    assert_eq!(renamed["previousDescription"], "原目录");
    let mut verified = request(&copy, &folder, "副本目录");
    verified["confirmIdentity"] = json!(true);
    copy.describe_directory(&folder, &verified).unwrap();
    assert_eq!(
        copy.directory_info(&folder).unwrap()["description"],
        "副本目录"
    );
    let parked = TempDir::new().unwrap();
    fs::rename(root.path().join("folder"), parked.path().join("folder")).unwrap();
    fs::create_dir(root.path().join("folder")).unwrap();
    assert!(p
        .describe_directory(&folder, &request(&p, &folder, "替换"))
        .is_err());
    drop(p);
    let p = open(root.path(), false);
    assert_eq!(
        p.directory_info(&folder).unwrap()["previousDescription"],
        "原目录"
    );
    assert_eq!(p.get(&folder).unwrap()["state"], "conflict");
}

#[test]
fn search_coverage_is_not_a_conflict_or_pagination_flag() {
    let root = TempDir::new().unwrap();
    for n in ["folder-a", "folder-b", "folder-c", "folder-d", "folder-e"] {
        fs::create_dir(root.path().join(n)).unwrap();
    }
    let p = open(root.path(), true);
    let query = json!({"query":"folder-","cursor":null,"limit":2});
    let first = p.page(&query, true).unwrap();
    assert!(first["nextCursor"].is_string());
    assert_eq!(first["partial"], false);
    p.db.execute_batch(
        "UPDATE nodes SET state='conflict' WHERE name='folder-a';
        UPDATE nodes SET scan='unscanned' WHERE name='folder-b';
        UPDATE nodes SET scan='scanning' WHERE name='folder-c';
        UPDATE nodes SET scan='incomplete' WHERE name='folder-d';
        UPDATE nodes SET index_mode='entryOnly',scan='excluded' WHERE name='folder-e';",
    )
    .unwrap();
    let page = p.page(&query, true).unwrap();
    assert_eq!(page["partial"], true);
    assert_eq!(
        page["coverage"],
        json!({"unscanned":1,"scanning":1,"incomplete":1,"excluded":1,"conflicts":1,"issues":0})
    );
    p.db.execute_batch("UPDATE nodes SET index_mode='full',scan='complete';")
        .unwrap();
    let page = p.page(&query, true).unwrap();
    assert_eq!(page["partial"], false);
    assert_eq!(page["coverage"]["conflicts"], 1);
}
