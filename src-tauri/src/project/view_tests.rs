use super::*;
use tempfile::TempDir;

fn lookup(p: &Project, filename: &str) -> String {
    p.db.query_row("SELECT id FROM nodes WHERE name=?", [filename], |row| {
        row.get(0)
    })
    .unwrap()
}

fn apply(p: &Project, change: V) -> String {
    let plan = p.plan(&change, None).unwrap();
    p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap()
}

#[test]
fn aliases_are_read_only_and_never_drive_names_or_order() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("真实根");
    fs::create_dir_all(root.join("目录")).unwrap();
    fs::write(root.join("A.txt"), "body").unwrap();
    fs::write(root.join("b.txt"), "other").unwrap();
    let p = Project::open(&root, true).unwrap();
    p.db.execute_batch(
        "UPDATE nodes SET custom_title=CASE name
         WHEN '.' THEN '原根标题' WHEN 'A.txt' THEN 'zzz' WHEN 'b.txt' THEN 'aaa'
         WHEN '目录' THEN '旧目录标题' END;",
    )
    .unwrap();
    drop(p);
    let p = Project::open(&root, false).unwrap();
    let rid = &p.rid;
    assert_eq!(p.get(rid).unwrap()["name"], "真实根");
    assert_eq!(p.get(rid).unwrap()["title"], "原根标题");
    let folder = lookup(&p, "目录");
    let uid = lookup(&p, "A.txt");
    let rows = p
        .page(&json!({"query":".txt","limit":10,"cursor":null}), true)
        .unwrap();
    assert_eq!(rows["items"][0]["name"], "A.txt");
    assert_eq!(rows["items"][1]["name"], "b.txt");
    let node = p.get(&uid).unwrap();
    let rev = p.rev().unwrap();
    let other = json!({"titleMode":"custom","title":"不应写入"});
    assert!(matches!(
        p.legacy_title(&node, &other),
        Err(Fault("FORBIDDEN", _))
    ));
    let mut change =
        json!({"op":"rename","nodeId":uid,"newName":"改名.txt","conflict":"fail","title":other});
    assert!(matches!(p.plan(&change, None), Err(Fault("FORBIDDEN", _))));
    assert_eq!(p.rev().unwrap(), rev);
    assert!(root.join("A.txt").is_file());
    // Even an older client's auto value must not erase the original label.
    change["title"] = json!({"titleMode":"auto"});
    assert_eq!(apply(&p, change), uid);
    assert_eq!(p.get(&uid).unwrap()["title"], "zzz");
    assert_eq!(
        apply(
            &p,
            json!({"op":"move","nodeId":uid,"parentId":folder,"beforeId":null,"conflict":"fail"})
        ),
        uid
    );
    assert_eq!(p.get(&folder).unwrap()["collapsed"], false);
    assert_eq!(
        apply(
            &p,
            json!({"op":"rename","nodeId":folder,"newName":"新目录","conflict":"fail",
        "title":{"titleMode":"custom","title":"旧目录标题"}})
        ),
        folder
    );
    drop(p);

    let p = Project::open(&root, false).unwrap();
    assert_eq!(p.get(&folder).unwrap()["title"], "旧目录标题");
    assert_eq!(p.get(&folder).unwrap()["collapsed"], true);
    let moved = p.get(&uid).unwrap();
    assert_eq!(moved["name"], "改名.txt");
    assert_eq!(moved["title"], "zzz");
    let rev = p.rev().unwrap();
    p.legacy_title(&moved, &json!({"titleMode":"auto"}))
        .unwrap();
    let cleared = p.get(&uid).unwrap();
    assert_eq!(cleared["titleMode"], "auto");
    assert_eq!(cleared["title"], "改名.txt");
    assert_eq!(p.rev().unwrap(), rev + 1);
    assert!(matches!(
        p.legacy_title(&cleared, &other),
        Err(Fault("FORBIDDEN", _))
    ));
    p.legacy_title(&cleared, &json!({"titleMode":"auto"}))
        .unwrap();
    assert_eq!(p.rev().unwrap(), rev + 1);
    assert_eq!(
        fs::read_to_string(root.join("新目录/改名.txt")).unwrap(),
        "body"
    );
    assert!(!root.join("旧目录标题").exists());
    assert!(!root.join("新目录/zzz").exists());
}

#[test]
fn browsing_preserves_cursors_plans_and_disk_flags_until_a_real_change() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("folder")).unwrap();
    fs::write(root.join("note.txt"), "v1").unwrap();
    let (p, mut scan) = Project::open_with_scan(root, true).unwrap();
    while !scan.done() {
        scan.batch(&p, false, |_| Ok(())).unwrap();
    }
    let uid = lookup(&p, "folder");
    let plan=p.plan(&json!({"op":"rename","nodeId":uid,"newName":"next","title":{"titleMode":"auto"},"conflict":"fail"}),None).unwrap();
    let mut request = json!({"nodeId":p.rid,"cursor":null,"limit":1});
    let first = p.page(&request, false).unwrap();
    request["cursor"] = first["nextCursor"].clone();
    assert!(request["cursor"].is_string());
    let folder = p.get(&uid).unwrap();
    let before = fs::read(root.join(".filemind")).unwrap();
    for collapsed in [false, true, false] {
        p.collapse(&folder, collapsed).unwrap();
        let current = p.get(&uid).unwrap();
        assert_eq!(current["collapsed"], collapsed);
        assert_eq!(current["version"], folder["version"]);
        assert_eq!(p.rev().unwrap(), first["revision"]);
        assert_eq!(
            p.page(&request, false).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    assert_eq!(before, fs::read(root.join(".filemind")).unwrap());
    p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap();
    assert!(root.join("next").is_dir());
    assert!(matches!(
        p.page(&request, false),
        Err(Fault("CURSOR_STALE", _))
    ));
    let current = p.get(&uid).unwrap();
    p.collapse(&current, true).unwrap();
    let rev = p.rev().unwrap();
    fs::write(root.join("next/new.txt"), "new").unwrap();
    p.collapse(&current, false).unwrap();
    assert!(p.rev().unwrap() > rev);
    assert_eq!(p.get(&uid).unwrap()["childCount"], 1);
}

#[test]
fn expanding_lazy_indexes_one_level_and_skips_excluded_entries() {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("lazy/deeper")).unwrap();
    fs::write(dir.path().join("lazy/deeper/note.txt"), "x").unwrap();
    fs::create_dir(dir.path().join("ignored")).unwrap();
    fs::write(dir.path().join("ignored/private.txt"), "y").unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    p.db.execute_batch(
        "UPDATE nodes SET index_mode='lazy' WHERE name='lazy';
        UPDATE nodes SET index_mode='entryOnly',scan='excluded' WHERE name='ignored';",
    )
    .unwrap();
    let lazy = lookup(&p, "lazy");
    let ignored = lookup(&p, "ignored");
    let rev = p.rev().unwrap();
    p.collapse(&p.get(&ignored).unwrap(), false).unwrap();
    assert_eq!(p.rev().unwrap(), rev);
    p.collapse(&p.get(&lazy).unwrap(), false).unwrap();
    assert_eq!(p.get(&lazy).unwrap()["scan"], "complete");
    assert_eq!(p.get(&lookup(&p, "deeper")).unwrap()["scan"], "unscanned");
    assert!(p.rev().unwrap() > rev);
    let indexed: i64 =
        p.db.query_row(
            "SELECT count(*) FROM nodes WHERE kind!='directory'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(indexed, 0);
}
