use super::*;

fn plan(p: &Project, draft: V) -> R<Plan> {
    p.plan(
        &json!({"op":"create","parentId":p.rid,"draft":draft,"conflict":"fail"}),
        None,
    )
}

#[test]
fn text_formats_create_and_save_plain_utf8_with_conflict_checks() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    for format in ["txt", "md", "csv", "json"] {
        let title = format!("稿件.1.{}", format.to_uppercase());
        let body = "\u{feff}未完成 {,\r\n第二行";
        let draft = json!({"kind":"text","title":title,"format":format,"text":body});
        let create = plan(&p, draft).unwrap();
        let uid = p.apply(&create, &id(), |_, _, _| Ok(())).unwrap();
        let path = p.path(&uid).unwrap();
        assert!(path.ends_with(format!("稿件.1.{format}")));
        assert_eq!(p.get(&uid).unwrap()["kind"], "text");
        assert_eq!(fs::read(&path).unwrap(), body.as_bytes());
        let doc = read(&path).unwrap().0;
        assert_eq!(doc["content"]["text"], "未完成 {,\r\n第二行");
        let update = json!({
            "expectedVersion":p.get(&uid).unwrap()["version"],
            "contentVersion":doc["contentVersion"],
            "content":{"kind":"text","text":"修改\n{"}
        });
        let saved = p.write_content(&uid, &update).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}修改\r\n{");
        fs::write(&path, "外部修改").unwrap();
        let conflict = p.write_content(
            &uid,
            &json!({
                "expectedVersion":saved["node"]["version"],
                "contentVersion":saved["contentVersion"],
                "content":{"kind":"text","text":"不覆盖"}
            }),
        );
        assert!(matches!(conflict, Err(Fault("CONTENT_CHANGED", _))));
        assert_eq!(fs::read_to_string(&path).unwrap(), "外部修改");
    }
}

#[test]
fn invalid_formats_fail_at_plan_and_staging_before_creation() {
    let dir = tempfile::tempdir().unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    let path = dir.path().join("item");
    for format in [
        json!(null),
        json!(1),
        json!(""),
        json!("MD"),
        json!(".md"),
        json!("exe"),
        json!("../csv"),
        json!(["json"]),
    ] {
        let draft = json!({"kind":"text","title":"无正文","format":format});
        assert!(matches!(
            plan(&p, draft.clone()),
            Err(Fault("INVALID_ARGUMENT", _))
        ));
        assert!(matches!(
            create(&path, &draft),
            Err(Fault("INVALID_ARGUMENT", _))
        ));
    }
    for kind in ["directory", "url", "docx", "xlsx", "pptx"] {
        let draft =
            json!({"kind":kind,"title":"非文本","format":"txt","url":"https://example.org/"});
        assert!(matches!(
            plan(&p, draft.clone()),
            Err(Fault("INVALID_ARGUMENT", _))
        ));
        assert!(matches!(
            create(&path, &draft),
            Err(Fault("INVALID_ARGUMENT", _))
        ));
    }
    assert!(!path.exists());
}

#[test]
fn csv_and_json_enforce_utf8_and_final_encoded_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("表格.CSV");
    fs::write(&path, [0xff, 0xff]).unwrap();
    assert!(matches!(read(&path), Err(Fault("UNSUPPORTED_CONTENT", _))));
    fs::write(&path, "\u{feff}初始\r\n").unwrap();
    let doc = read(&path).unwrap().0;
    let limit = 2 * 1024 * 1024;
    let data = json!({
        "contentVersion":doc["contentVersion"],
        "content":{"kind":"text","text":"a".repeat(limit-3) + "\n"}
    });
    assert!(matches!(
        save(&path, &data),
        Err(Fault("UNSUPPORTED_CONTENT", _))
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}初始\r\n");
    let exact = json!({
        "contentVersion":doc["contentVersion"],
        "content":{"kind":"text","text":"a".repeat(limit-5) + "\n"}
    });
    save(&path, &exact).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), limit as u64);
    let json_path = dir.path().join("数据.json");
    let draft = json!({"kind":"text","format":"json","text":"中".repeat(limit / 3 + 1)});
    assert!(matches!(
        create(&json_path, &draft),
        Err(Fault("UNSUPPORTED_CONTENT", _))
    ));
    assert!(!json_path.exists());
}

#[test]
fn legacy_csv_and_json_reclassify_once_without_changing_identity() {
    let dir = tempfile::tempdir().unwrap();
    let names = ["表格.cSv", "数据.JSON"];
    for name in names {
        fs::write(dir.path().join(name), "原文").unwrap();
    }
    fs::create_dir(dir.path().join("目录.json")).unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    assert_eq!(
        p.db.execute(
            "UPDATE nodes SET kind='file',custom_title='旧标题' WHERE kind='text'",
            []
        )
        .unwrap(),
        2
    );
    let old = names.map(|name| {
        p.db.query_row(
            "SELECT id,version,file_key FROM nodes WHERE name=?",
            [name],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .unwrap()
    });
    let revision = p.rev().unwrap();
    drop(p);

    let p = Project::open(dir.path(), false).unwrap();
    assert_eq!(p.rev().unwrap(), revision + 1);
    for (name, (uid, version, identity)) in names.into_iter().zip(old) {
        let node = p.get(&uid).unwrap();
        assert_eq!(node["name"], name);
        assert_eq!(node["title"], "旧标题");
        assert_eq!(node["kind"], "text");
        assert_eq!(node["version"], version + 1);
        let path = p.path(&uid).unwrap();
        assert_eq!(key(&path).unwrap(), identity);
        assert_eq!(read(&path).unwrap().0["content"]["text"], "原文");
    }
    assert!(!Scan::start(&p, &p.rid)
        .unwrap()
        .batch(&p, true, |_| Ok(()))
        .unwrap());
    assert_eq!(p.rev().unwrap(), revision + 1);
}

#[test]
fn legacy_text_migration_does_not_adopt_a_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("配置.json");
    fs::write(&path, "原文").unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    let uid: String =
        p.db.query_row("SELECT id FROM nodes WHERE kind='text'", [], |r| r.get(0))
            .unwrap();
    p.db.execute("UPDATE nodes SET kind='file' WHERE id=?", [&uid])
        .unwrap();
    drop(p);
    let original = dir.path().join("原件.json");
    fs::rename(&path, &original).unwrap();
    fs::write(&path, "新文件").unwrap();
    let p = Project::open(dir.path(), false).unwrap();
    let node = p.get(&uid).unwrap();
    assert_eq!(node["kind"], "file");
    assert_eq!(node["state"], "conflict");
    assert_eq!(fs::read_to_string(path).unwrap(), "新文件");
    assert_eq!(fs::read_to_string(original).unwrap(), "原文");
}
