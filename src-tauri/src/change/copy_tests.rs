use super::*;

fn fixture() -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    (dir, p)
}

fn apply(p: &Project, input: V) -> String {
    let plan = p.plan(&input, None).unwrap();
    p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap()
}

fn create(p: &Project, parent: &str, title: &str, directory: bool) -> String {
    let draft = if directory {
        json!({"title":title,"kind":"directory"})
    } else {
        json!({"title":title,"kind":"text","text":title})
    };
    apply(
        p,
        json!({"op":"create","parentId":parent,"conflict":"fail","draft":draft}),
    )
}

fn copy(uid: &str, parent: &str) -> V {
    json!({"op":"copy","nodeId":uid,"parentId":parent,"conflict":"keepBoth"})
}

fn describe(p: &Project, uid: &str, text: &str) {
    p.describe_directory(
        uid,
        &json!({"expectedVersion":p.get(uid).unwrap()["version"],
        "description":text,"confirmUpgrade":true}),
    )
    .unwrap();
}

fn child(p: &Project, parent: &str, name: &str) -> String {
    p.db.query_row(
        "SELECT id FROM nodes WHERE parent_id=? AND name=?",
        params![parent, name],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn quiet_missing_rows_do_not_block_copy_or_trash_and_are_not_duplicated() {
    let (_dir, p) = fixture();
    let dir = create(&p, &p.rid, "资料", true);
    let missing = create(&p, &dir, "已移走", true);
    create(&p, &missing, "旧文件", false);
    create(&p, &dir, "保留", false);
    let source = p.path(&dir).unwrap();
    fs::rename(p.path(&missing).unwrap(), p.root.join("其他位置")).unwrap();
    let mut scan = Scan::start(&p, &dir).unwrap();
    while !scan.done() {
        scan.batch(&p, false, |_| Ok(())).unwrap();
    }
    assert_eq!(p.get(&missing).unwrap()["state"], "missing");
    let duplicate = apply(&p, copy(&dir, &p.rid));
    let dest = p.path(&duplicate).unwrap();
    assert_eq!(p.get(&duplicate).unwrap()["childCount"], 1);
    assert_eq!(fs::read_to_string(dest.join("保留.txt")).unwrap(), "保留");
    assert!(!dest.join("已移走").exists());
    assert_eq!(p.get(&missing).unwrap()["state"], "missing");
    fs::write(source.join("未收录.txt"), "意外新增").unwrap();
    let trash = p.plan(&json!({"op":"trash","nodeId":dir}), None).unwrap();
    assert_eq!(trash.output["affectedDescendants"], 1);
    assert_eq!(trash.unindexed.len(), 1);
    assert!(trash.unindexed[0].ends_with("未收录.txt"));
    assert!(p.root.join("其他位置/旧文件.txt").is_file());
}

#[test]
fn copy_file_keeps_explicit_companion_and_nested_owners_after_reopen() {
    let (dir, p) = fixture();
    let doc = create(&p, &p.rid, "文档", false);
    let folder = create(&p, &p.rid, "摘录", true);
    let note = create(&p, &folder, "笔记", false);
    let sub = create(&p, &note, "子项", false);
    describe(&p, &folder, "显式归属");
    describe(&p, &note, "第二层");
    p.db.execute("UPDATE nodes SET scan='complete' WHERE id=?", [&folder])
        .unwrap();
    apply(&p, json!({"op":"attach","nodeId":doc,"directoryId":folder}));
    let unrelated = create(&p, &p.rid, "文档.txt.files", true);
    let before = p.rev().unwrap();
    let mut input = copy(&doc, &p.rid);
    input["conflict"] = json!("fail");
    assert!(matches!(
        p.plan(&input, None),
        Err(Fault("NAME_CONFLICT", _))
    ));
    let plan = p.plan(&copy(&doc, &p.rid), None).unwrap();
    assert_eq!(plan.output["companionFrom"], "摘录");
    assert_eq!(plan.output["companionTo"], "摘录 (2)");
    assert_eq!(plan.output["affectedDescendants"], 2);
    assert!(!plan.to.exists() && !plan.paired.as_ref().unwrap().1.exists());
    assert_eq!(p.rev().unwrap(), before);
    let copied = p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap();
    assert_ne!(copied, doc);
    assert_eq!(p.rev().unwrap(), before + 1);
    drop(p);
    let (p, mut scan) = Project::open_with_scan(dir.path(), false).unwrap();
    while !scan.done() {
        scan.batch(&p, false, |_| Ok(())).unwrap();
    }
    assert_eq!(p.get(&copied).unwrap()["container"], "摘录 (2)");
    assert_eq!(p.get(&doc).unwrap()["container"], "摘录");
    assert_eq!(p.get(&unrelated).unwrap()["kind"], "directory");
    let cloned_note = child(&p, &copied, "笔记.txt");
    let cloned_sub = child(&p, &cloned_note, "子项.txt");
    assert_ne!(cloned_note, note);
    assert_ne!(cloned_sub, sub);
    assert_eq!(
        p.directory_info(&copied).unwrap()["description"],
        "显式归属"
    );
    assert_eq!(
        p.directory_info(&cloned_note).unwrap()["description"],
        "第二层"
    );
    for (a, b) in [(&doc, &copied), (&note, &cloned_note), (&sub, &cloned_sub)] {
        let (a, b) = (p.path(a).unwrap(), p.path(b).unwrap());
        assert_ne!(key(&a).unwrap(), key(&b).unwrap());
        assert_eq!(fs::read(a).unwrap(), fs::read(b).unwrap());
    }
}

#[test]
fn directory_copy_preserves_modes_associations_order_and_unindexed_bytes() {
    let (_dir, p) = fixture();
    let folder = create(&p, &p.rid, "目录", true);
    describe(&p, &folder, "用途");
    let doc = create(&p, &folder, "文件", false);
    create(&p, &doc, "下级", false);
    describe(&p, &doc, "文件资料");
    for mode in ["lazy", "entryOnly"] {
        let uid = create(&p, &folder, mode, true);
        p.db.execute(
            "UPDATE nodes SET index_mode=?,scan=? WHERE id=?",
            params![
                mode,
                if mode == "lazy" {
                    "unscanned"
                } else {
                    "excluded"
                },
                uid
            ],
        )
        .unwrap();
        fs::write(p.path(&uid).unwrap().join("未收录.txt"), mode).unwrap();
    }
    fs::write(p.path(&folder).unwrap().join("新增.txt"), "实际内容").unwrap();
    let target = create(&p, &p.rid, "新父文件", false);
    let plan = p.plan(&copy(&folder, &target), None).unwrap();
    assert!(!plan.new_dir.as_ref().unwrap().exists());
    let dest = p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap();
    assert_eq!(p.directory_info(&dest).unwrap()["description"], "用途");
    let copied = child(&p, &dest, "文件.txt");
    assert_eq!(
        p.directory_info(&copied).unwrap()["description"],
        "文件资料"
    );
    assert_eq!(p.get(&copied).unwrap()["childCount"], 1);
    assert_eq!(p.get(&dest).unwrap()["childCount"], 4);
    let names =
        p.db.prepare("SELECT name FROM nodes WHERE parent_id=? ORDER BY sort_key,id")
            .unwrap()
            .query_map([&dest], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
    assert_eq!(names, ["文件.txt", "lazy", "entryOnly", "新增.txt"]);
    for mode in ["lazy", "entryOnly"] {
        let uid = child(&p, &dest, mode);
        let node = p.get(&uid).unwrap();
        assert_eq!(node["indexMode"], mode);
        assert!(node["childCount"].is_null());
        assert_eq!(
            p.db.query_row(
                "SELECT count(*) FROM nodes WHERE parent_id=?",
                [&uid],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            fs::read_to_string(p.path(&uid).unwrap().join("未收录.txt")).unwrap(),
            mode
        );
    }
}

#[test]
fn copy_rejects_cycles_stale_subtrees_and_unverified_ownership() {
    let (_dir, p) = fixture();
    let doc = create(&p, &p.rid, "文件", false);
    let note = create(&p, &doc, "下级", false);
    let target = create(&p, &p.rid, "目标", true);
    for parent in [&doc, &note] {
        assert!(matches!(
            p.plan(&copy(&doc, parent), None),
            Err(Fault("CYCLE", _))
        ));
    }
    assert!(matches!(
        p.plan(&copy(&p.rid, &target), None),
        Err(Fault("FORBIDDEN", _))
    ));
    let input = copy(&doc, &target);
    let plan = p.plan(&input, None).unwrap();
    fs::write(p.path(&note).unwrap(), "内容已修改").unwrap();
    assert!(matches!(
        p.apply(&plan, &id(), |_, _, _| Ok(())),
        Err(Fault("STALE_PLAN", _))
    ));
    assert!(!plan.to.exists());
    describe(&p, &doc, "原描述");
    let plan = p.plan(&input, None).unwrap();
    describe(&p, &doc, "新描述");
    assert!(matches!(
        p.apply(&plan, &id(), |_, _, _| Ok(())),
        Err(Fault("STALE_PLAN", _))
    ));
    p.db.execute(
        "UPDATE directory_descriptions SET directory_key='old' WHERE node_id=?",
        [&doc],
    )
    .unwrap();
    assert!(matches!(
        p.plan(&input, None),
        Err(Fault("REPAIR_REQUIRED", _))
    ));
    p.db.execute(
        "UPDATE nodes SET container_file_key=NULL WHERE id=?",
        [&doc],
    )
    .unwrap();
    assert!(matches!(
        p.plan(&input, None),
        Err(Fault("REPAIR_REQUIRED", _))
    ));
    assert!(p.path(&note).unwrap().is_file());
}

#[test]
fn copy_cancel_or_late_name_conflict_leaves_source_and_target_untouched() {
    let (_dir, p) = fixture();
    let doc = create(&p, &p.rid, "文件", false);
    let note = create(&p, &doc, "下级", false);
    let target = create(&p, &p.rid, "目标", true);
    let plan = p.plan(&copy(&doc, &target), None).unwrap();
    let result = p.apply(&plan, &id(), |n, _, _| {
        if n >= 2 {
            return err("IO_ERROR", "测试取消");
        }
        Ok(())
    });
    assert!(matches!(result, Err(Fault("IO_ERROR", _))));
    assert!(!plan.to.exists());
    assert!(!fs::read_dir(&p.root).unwrap().flatten().any(|e| e
        .file_name()
        .to_string_lossy()
        .starts_with(".filemind-stage-")));
    let conflict = &plan.paired.as_ref().unwrap().1;
    let result = p.apply(&plan, &id(), |_, _, commit| {
        if commit {
            fs::write(conflict, "外部内容")?;
        }
        Ok(())
    });
    assert!(matches!(result, Err(Fault("STALE_PLAN", _))));
    assert_eq!(fs::read_to_string(conflict).unwrap(), "外部内容");
    assert_eq!(fs::read_to_string(p.path(&note).unwrap()).unwrap(), "下级");
    assert!(!plan.to.exists());
}

#[test]
fn copy_never_restores_a_missing_sibling_or_claims_its_children() {
    let (_dir, p) = fixture();
    let source = create(&p, &p.rid, "同名", false);
    let target = create(&p, &p.rid, "目标", true);
    let old = create(&p, &target, "同名", false);
    let note = create(&p, &old, "原分支", false);
    fs::remove_file(p.path(&old).unwrap()).unwrap();
    let mut input = copy(&source, &target);
    input["conflict"] = json!("fail");
    assert!(matches!(
        p.plan(&input, None),
        Err(Fault("NAME_CONFLICT", _))
    ));
    let new = apply(&p, copy(&source, &target));
    assert_ne!(new, old);
    assert_eq!(p.get(&new).unwrap()["name"], "同名 (2).txt");
    assert!(p.get(&new).unwrap()["container"].is_null());
    assert_eq!(p.get(&note).unwrap()["parentId"], old);
    assert!(p.path(&note).unwrap().is_file());
    assert!(!p.path(&target).unwrap().join("同名.txt").exists());
}

#[test]
fn copy_never_publishes_untracked_additions_to_staging() {
    let (_dir, p) = fixture();
    let folder = create(&p, &p.rid, "资料", true);
    create(&p, &folder, "内容", false);
    let plan = p.plan(&copy(&folder, &p.rid), None).unwrap();
    let mut extra = PathBuf::new();
    let result = p.apply(&plan, &id(), |_, _, commit| {
        if commit {
            extra = fs::read_dir(&p.root)?
                .flatten()
                .map(|entry| entry.path().join("item"))
                .find(|path| path.is_dir())
                .unwrap()
                .join("外部文件");
            fs::write(&extra, "保留")?;
        }
        Ok(())
    });
    assert!(matches!(result, Err(Fault("SOURCE_CHANGED", _))));
    assert_eq!(fs::read_to_string(extra).unwrap(), "保留");
    assert!(!plan.to.exists());
}

#[test]
fn move_and_copy_reserve_both_names_and_trash_rechecks_each_item() {
    let (_dir, p) = fixture();
    let target = create(&p, &p.rid, "目标", true);
    let doc = create(&p, &p.rid, "文件", false);
    create(&p, &doc, "下级", false);
    let occupied = create(&p, &target, "文件.txt.files", true);
    for op in ["move", "copy"] {
        let mut input =
            json!({"op":op,"nodeId":doc,"parentId":target,"conflict":"fail","beforeId":null});
        assert!(matches!(
            p.plan(&input, None),
            Err(Fault("NAME_CONFLICT", _))
        ));
        input["conflict"] = json!("keepBoth");
        let plan = p.plan(&input, None).unwrap();
        assert_ne!(plan.paired.as_ref().unwrap().1, p.path(&occupied).unwrap());
        if op == "copy" {
            p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap();
        }
    }
    let move_plan = p.plan(&json!({"op":"move","nodeId":doc,"parentId":target,"conflict":"keepBoth","beforeId":null}),None).unwrap();
    p.apply(&move_plan, &id(), |_, _, _| Ok(())).unwrap();
    let first = p
        .plan(&json!({"op":"trash","nodeId":occupied}), None)
        .unwrap();
    let second = p.plan(&json!({"op":"trash","nodeId":doc}), None).unwrap();
    let bin = p.root.join("模拟回收");
    p.trash_with(&first, &id(), &mut |_, _, _| Ok(()), |path| {
        move_new(path, &bin)
    })
    .unwrap();
    let late = p.container(&doc).unwrap().unwrap().join("新文件");
    fs::write(&late, b"keep").unwrap();
    assert!(matches!(
        p.trash_with(&second, &id(), &mut |_, _, _| Ok(()), |_| panic!(
            "stale trash"
        )),
        Err(Fault("STALE_PLAN", _))
    ));
    assert_eq!(fs::read(&late).unwrap(), b"keep");
}
