use super::*;
use tempfile::TempDir;

fn lookup(p: &Project, name: &str) -> String {
    p.db.query_row("SELECT id FROM nodes WHERE name=?", [name], |r| r.get(0))
        .unwrap()
}

#[test]
fn only_one_explicit_absolute_directory_is_accepted() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("空 格 目录");
    fs::create_dir(&path).unwrap();
    let flag = std::ffi::OsString::from("--open-folder");
    let arg = path.as_os_str().to_owned();
    assert!(parse([arg.clone()].into_iter()).is_none());
    assert!(parse([flag.clone()].into_iter()).unwrap().is_err());
    assert!(parse([flag.clone(), arg.clone(), arg.clone()].into_iter())
        .unwrap()
        .is_err());
    let req = parse([flag, arg].into_iter()).unwrap().unwrap();
    assert!(req.bind);
    assert_eq!(req.root, fs::canonicalize(&path).unwrap());
    assert!(!path.join(".filemind").exists());
    assert!(resolve(Path::new("relative")).is_err());
    assert!(resolve(&path.join("..")).is_err());
    assert!(resolve(&path.join("missing")).is_err());
    fs::write(path.join("abc"), "abc").unwrap();
    assert!(resolve(&path.join("abc")).is_err());
    fs::create_dir(path.join(".filemind-recycle")).unwrap();
    assert!(resolve(&path.join(".filemind-recycle")).is_err());
}

#[test]
fn nearest_marker_wins_even_when_unreadable_as_an_index() {
    let dir = TempDir::new().unwrap();
    let child = dir.path().join("最近");
    let leaf = child.join("目标");
    fs::create_dir_all(&leaf).unwrap();
    fs::write(dir.path().join(".filemind"), "outer").unwrap();
    fs::write(child.join(".filemind"), "invalid").unwrap();
    for path in [&child, &leaf] {
        let req = resolve(path).unwrap();
        assert_eq!(req.root, fs::canonicalize(&child).unwrap());
        assert!(!req.bind);
        assert_eq!(req.relative, path.strip_prefix(&child).unwrap());
    }
    assert!(!leaf.join(".filemind").exists());
    assert_eq!(fs::read(child.join(".filemind")).unwrap(), b"invalid");
    fs::create_dir(leaf.join(".filemind")).unwrap();
    assert_eq!(resolve(&leaf).unwrap_err().0, "INDEX_INVALID");
}

#[test]
fn legacy_marker_and_unsafe_ancestor_block_first_bind() {
    let dir = TempDir::new().unwrap();
    let child = dir.path().join("child");
    fs::create_dir(&child).unwrap();
    fs::write(dir.path().join(".filemind.json"), "{}").unwrap();
    assert_eq!(resolve(&child).unwrap_err().0, "INDEX_INVALID");
    assert!(!child.join(".filemind").exists());
    #[cfg(windows)]
    {
        for path in [
            r"C:child",
            r"\\.\pipe\test",
            r"\\?\GLOBALROOT\Device",
            r"C:\test:stream",
        ] {
            assert_eq!(resolve(Path::new(path)).unwrap_err().0, "INVALID_ARGUMENT");
        }
    }
}

#[test]
fn startup_rechecks_new_ancestor_and_never_rebinds_a_vanished_index() {
    let dir = TempDir::new().unwrap();
    let child = dir.path().join("child");
    fs::create_dir(&child).unwrap();
    let initial = resolve(&child).unwrap();
    assert!(initial.bind);
    let index = dir.path().join(".filemind");
    fs::write(&index, "concurrent launch").unwrap();
    let updated = initial.recheck().unwrap();
    assert!(!updated.bind);
    assert_eq!(updated.root, fs::canonicalize(dir.path()).unwrap());
    assert_eq!(updated.relative, Path::new("child"));
    assert!(!child.join(".filemind").exists());
    let at_root = resolve(dir.path()).unwrap();
    fs::remove_file(index).unwrap();
    assert_eq!(updated.recheck().unwrap_err().0, "SOURCE_CHANGED");
    assert_eq!(at_root.recheck().unwrap_err().0, "SOURCE_CHANGED");
}

#[test]
fn receiving_end_is_confined_to_existing_project_and_normal_directories() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let index = root.join(".filemind");
    fs::write(&index, "project").unwrap();
    fs::create_dir(root.join("child")).unwrap();
    fs::write(root.join("file"), "file").unwrap();
    let req = Request::received(&root, Path::new("child")).unwrap();
    assert_eq!(req.root, root);
    assert_eq!(req.relative, Path::new("child"));
    assert!(!req.bind);
    for bad in [
        root.as_path(),
        Path::new("../escape"),
        Path::new(".filemind-recycle"),
        Path::new("file"),
    ] {
        assert!(Request::received(&root, bad).is_err());
    }
    fs::write(root.join("child").join(".filemind"), "nested").unwrap();
    assert_eq!(
        Request::received(&root, Path::new("child")).unwrap_err().0,
        "SOURCE_CHANGED"
    );
    fs::remove_file(index).unwrap();
    assert_eq!(
        Request::received(&root, Path::new("")).unwrap_err().0,
        "SOURCE_CHANGED"
    );
}

#[test]
fn only_selected_branch_is_reconciled_including_lazy_and_offline_changes() {
    let dir = TempDir::new().unwrap();
    let leaf = dir.path().join("选中").join("下级").join("目标");
    fs::create_dir_all(&leaf).unwrap();
    fs::create_dir_all(dir.path().join("无关").join("不可提前扫描")).unwrap();
    let (p, background) = Project::open_with_scan(dir.path(), true).unwrap();
    assert!(!background.done());
    p.db.execute("UPDATE nodes SET index_mode='lazy' WHERE name='选中'", [])
        .unwrap();
    let result = resolve(&leaf)
        .unwrap()
        .finish(&p, Some(json!({"sessionId":p.session})));
    assert_eq!(result["nodeId"], lookup(&p, "目标"));
    assert!(result["warning"].is_null());
    assert_eq!(result["project"]["sessionId"], p.session);
    assert_eq!(p.get(&lookup(&p, "无关")).unwrap()["scan"], "unscanned");
    assert_eq!(p.get(&lookup(&p, "目标")).unwrap()["scan"], "unscanned");
    let added = leaf.join("新增");
    fs::create_dir(&added).unwrap();
    let request = resolve(&added).unwrap();
    let result = request.finish(&p, None);
    assert!(result["project"].is_null());
    assert_eq!(result["nodeId"], lookup(&p, "新增"));
    let rev = p.rev().unwrap();
    assert_eq!(request.finish(&p, None), result);
    assert_eq!(p.rev().unwrap(), rev);
    assert!(!added.join(".filemind").exists());
}

#[test]
fn companion_uses_owner_and_missing_owner_is_not_exposed() {
    let dir = TempDir::new().unwrap();
    let container = dir.path().join("摘录");
    fs::create_dir(&container).unwrap();
    let file = dir.path().join("参考资料.txt");
    fs::write(&file, "hello").unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    let owner = lookup(&p, "参考资料.txt");
    let folder = lookup(&p, "摘录");
    Scan::start(&p, &folder)
        .unwrap()
        .batch(&p, true, |_| Ok(()))
        .unwrap();
    let plan = p
        .plan(
            &json!({"op":"attach","nodeId":owner,"directoryId":folder}),
            None,
        )
        .unwrap();
    p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap();
    let request = resolve(&container).unwrap();
    assert_eq!(request.finish(&p, None)["nodeId"], owner);
    let leaf = container.join("笔记");
    fs::create_dir(&leaf).unwrap();
    let result = resolve(&leaf).unwrap().finish(&p, None);
    let child = lookup(&p, "笔记");
    assert_eq!(result["nodeId"], child);
    assert_eq!(p.get(&child).unwrap()["parentId"], owner);
    fs::remove_file(file).unwrap();
    let result = request.finish(&p, None);
    assert_eq!(result["nodeId"], p.rid);
    assert!(result["warning"].is_string());
}

#[test]
fn excluded_directory_stops_at_visible_entry_and_never_gains_children() {
    let dir = TempDir::new().unwrap();
    let leaf = dir.path().join("排除").join("下级");
    fs::create_dir_all(&leaf).unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    p.db.execute(
        "UPDATE nodes SET index_mode='entryOnly',scan='excluded' WHERE name='排除'",
        [],
    )
    .unwrap();
    let result = resolve(&leaf).unwrap().finish(&p, None);
    assert_eq!(result["nodeId"], lookup(&p, "排除"));
    assert!(result["warning"].as_str().unwrap().contains("仅登记"));
    assert_eq!(
        p.db.query_row("SELECT count(*) FROM nodes", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn received_focus_is_consumed_once_and_cannot_change_projects() {
    let dir = TempDir::new().unwrap();
    let p = Project::open(dir.path(), true).unwrap();
    let mut inbox = Inbox::default();
    *inbox.pending.lock().unwrap() = Some(PathBuf::new());
    let req = inbox.take(Some(&p)).unwrap().unwrap();
    assert_eq!(req.finish(&p, None)["nodeId"], p.rid);
    assert!(inbox.take(Some(&p)).unwrap().is_none());
    let nested = dir.path().join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join(".filemind"), "another project").unwrap();
    *inbox.pending.lock().unwrap() = Some("nested".into());
    assert_eq!(inbox.take(Some(&p)).unwrap_err().0, "SOURCE_CHANGED");
    *inbox.pending.lock().unwrap() = Some("nested".into());
    inbox.close();
    assert!(inbox.take(None).unwrap().is_none());
}
