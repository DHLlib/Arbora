use super::*;
use crate::scan::Scan;

struct Fixture {
    _temp: tempfile::TempDir,
    project: Project,
    uid: String,
    path: PathBuf,
}

fn fixture() -> Fixture {
    let base = std::env::current_dir()
        .unwrap()
        .join("target")
        .join("filemind-tests");
    fs::create_dir_all(&base).unwrap();
    let temp = tempfile::Builder::new()
        .prefix("write-")
        .tempdir_in(base)
        .unwrap();
    let root = temp.path().join("隔离项目");
    fs::create_dir(&root).unwrap();
    let path = root.join("笔记.txt");
    fs::write(&path, "旧内容").unwrap();
    let project = Project::open(&root, true).unwrap();
    let uid = project
        .db
        .query_row("SELECT id FROM nodes WHERE name='笔记.txt'", [], |row| {
            row.get(0)
        })
        .unwrap();
    Fixture {
        _temp: temp,
        project,
        uid,
        path,
    }
}

fn draft(fixture: &Fixture, text: &str) -> V {
    json!({
        "expectedVersion": fixture.project.get(&fixture.uid).unwrap()["version"],
        "contentVersion": read(&fixture.path).unwrap().0["contentVersion"],
        "content": {"kind":"text","text":text},
    })
}

fn indexed_key(project: &Project, uid: &str) -> String {
    project
        .db
        .query_row("SELECT file_key FROM nodes WHERE id=?", [uid], |row| {
            row.get(0)
        })
        .unwrap()
}

fn assert_repair(error: Fault) {
    assert_eq!(error.0, "REPAIR_REQUIRED");
    assert!(error.1.contains("磁盘"), "{error:?}");
    assert!(error.1.contains("重新核对"), "{error:?}");
    assert!(error.1.contains("草稿"), "{error:?}");
}

#[test]
fn commit_failure_preserves_disk_content_and_reconciles() {
    let fixture = fixture();
    let project = &fixture.project;
    let old_key = indexed_key(project, &fixture.uid);
    let old_version = project.get(&fixture.uid).unwrap()["version"].clone();
    let old_revision = project.rev().unwrap();
    project
        .db
        .execute_batch(&format!(
            "CREATE TEMP TRIGGER fail_content_write BEFORE UPDATE ON nodes
             WHEN NEW.id='{}' AND NEW.version<>OLD.version
             BEGIN SELECT RAISE(ABORT,'测试注入的索引事务失败'); END;",
            fixture.uid
        ))
        .unwrap();

    let error = project
        .write_content(&fixture.uid, &draft(&fixture, "本次已写入"))
        .unwrap_err();

    assert_repair(error);
    assert_eq!(fs::read_to_string(&fixture.path).unwrap(), "本次已写入");
    assert_eq!(indexed_key(project, &fixture.uid), old_key);
    assert_eq!(project.get(&fixture.uid).unwrap()["version"], old_version);
    assert_eq!(project.rev().unwrap(), old_revision);

    project
        .db
        .execute_batch("DROP TRIGGER temp.fail_content_write")
        .unwrap();
    Scan::refresh(project, &fixture.uid)
        .unwrap()
        .batch(project, true, |_| Ok(()))
        .unwrap();
    assert_eq!(
        indexed_key(project, &fixture.uid),
        key(&fixture.path).unwrap()
    );
    assert_eq!(
        fs::canonicalize(project.path(&fixture.uid).unwrap()).unwrap(),
        fs::canonicalize(&fixture.path).unwrap()
    );
    assert_eq!(
        read(&fixture.path).unwrap().0["content"]["text"],
        "本次已写入"
    );
}

#[test]
fn readback_failure_preserves_disk_content_without_index_update() {
    let fixture = fixture();
    let project = &fixture.project;
    let old_key = indexed_key(project, &fixture.uid);
    let old_version = project.get(&fixture.uid).unwrap()["version"].clone();
    fail_next_save_readback();

    let error = project
        .write_content(&fixture.uid, &draft(&fixture, "回读失败前已写入"))
        .unwrap_err();

    assert_repair(error);
    assert_eq!(
        fs::read_to_string(&fixture.path).unwrap(),
        "回读失败前已写入"
    );
    assert_eq!(indexed_key(project, &fixture.uid), old_key);
    assert_eq!(project.get(&fixture.uid).unwrap()["version"], old_version);
}

#[test]
fn external_replacement_after_persist_is_not_reported_as_saved_content() {
    let fixture = fixture();
    let project = &fixture.project;
    let old_key = indexed_key(project, &fixture.uid);
    let path = fixture.path.clone();
    after_next_save_persist(move |target| {
        let replacement = target.with_extension("external.tmp");
        fs::write(&replacement, "外部替换内容").unwrap();
        fs::rename(replacement, target).unwrap();
    });

    let error = project
        .write_content(&fixture.uid, &draft(&fixture, "本次写入内容"))
        .unwrap_err();

    assert_repair(error);
    assert_eq!(fs::read_to_string(&path).unwrap(), "外部替换内容");
    assert_eq!(indexed_key(project, &fixture.uid), old_key);
    Scan::refresh(project, &fixture.uid)
        .unwrap()
        .batch(project, true, |_| Ok(()))
        .unwrap();
    assert_eq!(indexed_key(project, &fixture.uid), key(&path).unwrap());
    assert_eq!(read(&path).unwrap().0["content"]["text"], "外部替换内容");
}

#[test]
fn in_place_rewrite_after_persist_is_not_reported_as_saved_content() {
    let fixture = fixture();
    let project = &fixture.project;
    let old_key = indexed_key(project, &fixture.uid);
    after_next_save_persist(|target| {
        fs::write(target, "同文件外部改写").unwrap();
    });

    let error = project
        .write_content(&fixture.uid, &draft(&fixture, "本次写入内容"))
        .unwrap_err();

    assert_repair(error);
    assert_eq!(fs::read_to_string(&fixture.path).unwrap(), "同文件外部改写");
    assert_eq!(indexed_key(project, &fixture.uid), old_key);
    Scan::refresh(project, &fixture.uid)
        .unwrap()
        .batch(project, true, |_| Ok(()))
        .unwrap();
    assert_eq!(
        read(&fixture.path).unwrap().0["content"]["text"],
        "同文件外部改写"
    );
}
