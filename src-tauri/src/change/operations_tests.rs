use super::*;

const PATHS: &str = r#"{"from":"a.txt","to":"b.txt","companionFrom":null,"companionTo":null}"#;

fn scalar(p: &Project, sql: &str) -> i64 {
    p.db.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn insert(p: &Project, job: &str, phase: &str, steps: &str) {
    p.db.prepare_cached(
        "INSERT INTO operations(id,phase,steps_json,updated_at) VALUES(?,?,?,datetime('now'))",
    )
    .unwrap()
    .execute(params![job, phase, steps])
    .unwrap();
}

fn versions(p: &Project) -> (i64, i64) {
    (
        p.rev().unwrap(),
        scalar(p, "SELECT sum(version) FROM nodes"),
    )
}

#[test]
fn ten_thousand_transitions_and_legacy_rows_are_bounded_on_disk() {
    let root = tempfile::tempdir().unwrap();
    let p = Project::open(root.path(), true).unwrap();
    let initial = versions(&p);
    let pages = scalar(&p, "PRAGMA page_count");
    // Fixed tree, real index file. Group synthetic journal transitions to
    // avoid timing 10,000 full syncs. Actual apply paths have separate tests.
    for _ in 0..40 {
        let tx = p.db.unchecked_transaction().unwrap();
        for n in 0..250 {
            let job = id();
            insert(&p, &job, "prepared", PATHS);
            tx.prepare_cached("UPDATE operations SET phase='diskApplied' WHERE id=?")
                .unwrap()
                .execute([&job])
                .unwrap();
            p.finish_operation(&job, if n % 2 == 0 { "committed" } else { "reverted" })
                .unwrap();
        }
        tx.commit().unwrap();
        assert_eq!(scalar(&p, "SELECT count(*) FROM operations"), 0);
    }
    assert_eq!(scalar(&p, "PRAGMA page_count"), pages);

    let tx = p.db.unchecked_transaction().unwrap();
    // One entire batch of unknown rows must not starve later candidates.
    for _ in 0..256 {
        insert(&p, &id(), "committed", r#"{"op":"future"}"#);
    }
    for n in 0..10_000 {
        insert(
            &p,
            &id(),
            if n % 2 == 0 { "committed" } else { "reverted" },
            PATHS,
        );
    }
    tx.commit().unwrap();
    let full = scalar(&p, "PRAGMA page_count");
    assert!(full > pages);
    drop(p);
    for _ in 0..2 {
        let p = Project::open(root.path(), false).unwrap();
        assert_eq!(versions(&p), initial);
        assert_eq!(scalar(&p, "SELECT count(*) FROM operations"), 256);
        assert_eq!(
            scalar(
                &p,
                "SELECT count(*) FROM operations WHERE json_extract(steps_json,'$.op')='future'"
            ),
            256
        );
        assert_eq!(scalar(&p, "PRAGMA page_count"), full);
        assert!(scalar(&p, "PRAGMA freelist_count") > 0);
    }
}

#[test]
fn maintenance_preserves_pending_unknown_and_ignored_repairs() {
    let root = tempfile::tempdir().unwrap();
    let p = Project::open(root.path(), true).unwrap();
    for phase in ["prepared", "diskApplied", "needsRepair"] {
        insert(&p, phase, phase, PATHS);
    }
    for raw in [
        "null",
        "[]",
        "{}",
        r#"{"op":"trash"}"#,
        r#"{"from":"../a","to":"b","companionFrom":null,"companionTo":null}"#,
        r#"{"from":"a","to":"b","companionFrom":null,"companionTo":null,"extra":1}"#,
    ] {
        insert(&p, &id(), "reverted", raw);
    }
    insert(&p, "linked", "committed", PATHS);
    p.db.execute_batch(
        "INSERT INTO issues(id,part,reason,message,paths_json,ignored)
         VALUES('operation:linked','project','interrupted','保留','[]',1);",
    )
    .unwrap();
    let before = scalar(&p, "SELECT count(*) FROM operations");
    insert(&p, "known", "reverted", PATHS);
    p.prune_finished_operations().unwrap();
    assert_eq!(scalar(&p, "SELECT count(*) FROM operations"), before);
    assert_eq!(
        scalar(&p, "SELECT count(*) FROM operations WHERE id='known'"),
        0
    );
    drop(p);
    for _ in 0..2 {
        let p = Project::open(root.path(), false).unwrap();
        assert_eq!(scalar(&p, "SELECT count(*) FROM operations"), before);
        assert_eq!(
            scalar(
                &p,
                "SELECT count(*) FROM operations WHERE phase='needsRepair'"
            ),
            3
        );
        assert_eq!(scalar(&p, "SELECT count(*) FROM issues WHERE ignored=1"), 1);
    }
}

#[test]
fn failed_pruning_preserves_commit_and_retries_without_touching_staging() {
    let root = tempfile::tempdir().unwrap();
    let p = Project::open(root.path(), true).unwrap();
    let plan = p
        .plan(
            &json!({"op":"create","parentId":p.rid,"conflict":"fail",
        "draft":{"kind":"text","title":"稿件","text":"正文"}}),
            None,
        )
        .unwrap();
    p.db.execute_batch(
        "CREATE TRIGGER fail_cleanup BEFORE DELETE ON operations
         BEGIN SELECT RAISE(ABORT,'injected cleanup failure'); END;",
    )
    .unwrap();
    let job = id();
    let node = p
        .apply(&plan, &job, |_, _, committing| {
            if committing {
                let stage = fs::read_dir(&p.root)?
                    .flatten()
                    .map(|e| e.path())
                    .find(|path| path.join("item").is_file())
                    .unwrap();
                fs::write(stage.join("外部.txt"), "外部新增")?;
            }
            Ok(())
        })
        .unwrap();
    let stage: String = p.db.query_row(
        "SELECT json_extract(steps_json,'$.staging') FROM operations WHERE id=? AND phase='committed'",
        [&job], |r| r.get(0),
    ).unwrap();
    let stage = p.root.join(stage);
    assert_eq!(
        fs::read_to_string(stage.join("外部.txt")).unwrap(),
        "外部新增"
    );
    fs::write(stage.join("item"), "外部文件").unwrap();
    let before = versions(&p);
    drop(p);
    let p = Project::open(root.path(), false).unwrap();
    assert_eq!(scalar(&p, "SELECT count(*) FROM operations"), 1);
    assert_eq!(versions(&p), before);
    p.db.execute_batch("DROP TRIGGER fail_cleanup").unwrap();
    drop(p);
    for _ in 0..2 {
        let p = Project::open(root.path(), false).unwrap();
        assert_eq!(scalar(&p, "SELECT count(*) FROM operations"), 0);
        assert_eq!(versions(&p), before);
        assert_eq!(fs::read_to_string(p.path(&node).unwrap()).unwrap(), "正文");
        assert_eq!(fs::read_to_string(stage.join("item")).unwrap(), "外部文件");
    }
}

#[test]
fn private_benchmark_index_skips_maintenance() {
    let root = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let p = Project::open(root.path(), true).unwrap();
    insert(&p, "old", "committed", PATHS);
    drop(p);
    let index = copy.path().join(".filemind");
    fs::copy(root.path().join(".filemind"), &index).unwrap();
    let (p, _) = Project::open_index(root.path(), false, &index).unwrap();
    assert_eq!(scalar(&p, "SELECT count(*) FROM operations"), 1);
}

#[test]
fn legacy_trash_preview_and_confirmed_recovery_are_pruned() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("a.txt"), "保留").unwrap();
    let p = Project::open(root.path(), true).unwrap();
    let node: String =
        p.db.query_row("SELECT id FROM nodes WHERE name='a.txt'", [], |r| r.get(0))
            .unwrap();
    let plan = p.plan(&json!({"op":"trash","nodeId":node}), None).unwrap();
    insert(&p, "preview", "committed", &plan.output.to_string());
    let mut log = json!({"op":"rename","nodeId":node,"parentId":p.rid,
        "from":"a.txt","to":"b.txt","fromKey":key(&p.path(&node).unwrap()).unwrap(),
        "companionFrom":null,"companionTo":null,"companionKey":null});
    insert(&p, "renamed", "reverted", &log.to_string());
    insert(&p, "original", "prepared", &log.to_string());
    log["op"] = json!("future");
    insert(&p, "unknown", "committed", &log.to_string());
    let initial = versions(&p);
    drop(p);
    for _ in 0..2 {
        let p = Project::open(root.path(), false).unwrap();
        assert_eq!(versions(&p), initial);
        assert_eq!(scalar(&p, "SELECT count(*) FROM operations"), 1);
        assert_eq!(
            scalar(&p, "SELECT count(*) FROM operations WHERE id='unknown'"),
            1
        );
        assert_eq!(fs::read_to_string(p.path(&node).unwrap()).unwrap(), "保留");
    }
}

#[test]
fn cancelled_import_preserves_untracked_files_and_replacements() {
    let root = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let p = Project::open(root.path(), true).unwrap();
    fs::write(source.path().join("a.txt"), "来源").unwrap();
    let plan = p
        .plan(
            &json!({"op":"import","parentId":p.rid,"indexMode":"full",
        "conflict":"fail"}),
            Some(source.path().to_owned()),
        )
        .unwrap();
    let mut item = PathBuf::new();
    let result = p.apply(&plan, &id(), |_, _, committing| {
        if committing {
            item = fs::read_dir(&p.root)?
                .flatten()
                .map(|e| e.path().join("item"))
                .find(|path| path.is_dir())
                .unwrap();
            fs::write(item.join("a.txt"), "外部修改后的正文")?;
            fs::write(item.join("新增.txt"), "外部新增")?;
            return err("IO_ERROR", "模拟取消");
        }
        Ok(())
    });
    assert!(matches!(result, Err(Fault("IO_ERROR", _))));
    assert_eq!(
        fs::read_to_string(item.join("a.txt")).unwrap(),
        "外部修改后的正文"
    );
    assert_eq!(
        fs::read_to_string(item.join("新增.txt")).unwrap(),
        "外部新增"
    );
    assert_eq!(
        fs::read_to_string(source.path().join("a.txt")).unwrap(),
        "来源"
    );
    assert_eq!(scalar(&p, "SELECT count(*) FROM operations"), 0);
}
