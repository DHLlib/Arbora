//! Disposable filesystem fixtures only. Never invoke a real desktop or trash command.
use crate::{directory::Reader, disk::*, platform, project::Project, scan::Scan};
use std::{fs, path::Path};
use tempfile::tempdir;

#[test]
fn open_errors_keep_the_ipc_code_and_identify_the_failed_step() {
    let path = Path::new(r"\\?\D:\movies\.filemind");
    let denied = path_error("创建项目索引", path)(Fault("ACCESS_DENIED", "拒绝访问".into()));
    assert_eq!(denied.0, "ACCESS_DENIED");
    assert_eq!(denied.1, r"无法创建项目索引「D:\movies\.filemind」。拒绝访问");
    assert_eq!(display_path(r"\\?\UNC\server\share"), r"\\server\share");
    let busy = path_error("锁定项目目录", path)(Fault("INDEX_BUSY", "项目已打开".into()));
    assert_eq!(busy.1, "项目已打开");
}

#[cfg(windows)]
#[test]
fn read_only_index_allows_inspection_but_rejects_a_writable_session() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("movies");
    fs::create_dir(&root).unwrap();
    drop(Project::open(&root, true).unwrap());
    let index = root.join(".filemind");
    let original = fs::read(&index).unwrap();
    let permissions = fs::metadata(&index).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&index, readonly).unwrap();
    let inspect = open_index_file(&index, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY);
    assert!(inspect.unwrap().is_readonly(rusqlite::MAIN_DB).unwrap());
    let result = Project::open(&root, false);
    fs::set_permissions(&index, permissions).unwrap();
    let Err(Fault(code, message)) = result else {
        panic!("read-only index admitted as a writable session");
    };
    assert_eq!(code, "ACCESS_DENIED");
    assert!(message.contains(r"movies\.filemind"), "{message}");
    assert_eq!(fs::read(&index).unwrap(), original);
    Project::open(&root, false).unwrap();
}

fn listing(root: &Path) -> crate::directory::Listing {
    let root = fs::canonicalize(root).unwrap();
    Reader::default()
        .list(&root, &root, &key(&root).unwrap())
        .unwrap()
}

#[test]
fn reserved_names_are_not_a_blanket_exclusion() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for s in [
        ".filemind",
        ".filemind-journal",
        ".filemind-shm",
        ".filemind-wal",
        ".filemind-recycle",
        ".filemind-stage-x3H1yQ",
        ".filemind-trash-02460020-e025-4f20-8674-997cf7dea0a3",
    ] {
        assert!(internal_name(s));
        fs::write(root.join(s), b"").unwrap();
    }
    fs::write(root.join("~$test.docx"), b"").unwrap();
    assert!(!listing(root).incomplete);
    for s in [
        ".filemind-notes",
        ".filemind-stage-notes",
        ".filemind-trash-manual",
    ] {
        assert!(!internal_name(s));
        fs::create_dir(root.join(s)).unwrap();
        let out = listing(root);
        assert!(out.incomplete && out.entries.is_empty());
        fs::remove_dir(root.join(s)).unwrap();
    }
}

#[test]
fn unsupported_entry_leaves_a_coverage_issue_until_rescanned() {
    let tmp = tempdir().unwrap();
    let unknown = tmp.path().join(".filemind-notes");
    fs::write(&unknown, b"external").unwrap();
    let project = Project::open(tmp.path(), true).unwrap();
    assert_eq!(project.get(&project.rid).unwrap()["scan"], "incomplete");
    assert_eq!(fs::read(&unknown).unwrap(), b"external");
    fs::rename(unknown, tmp.path().join("notes")).unwrap();
    Scan::start(&project, &project.rid)
        .unwrap()
        .batch(&project, true, |_| Ok(()))
        .unwrap();
    assert_eq!(project.get(&project.rid).unwrap()["scan"], "complete");
}

#[test]
fn file_identity_survives_move_without_overwriting_a_competitor() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::write(&a, b"chosen").unwrap();
    let file = identity_handle(&a).unwrap();
    fs::write(&b, b"other").unwrap();
    assert!(matches!(
        platform::move_new(&a, &b),
        Err(Fault("NAME_CONFLICT", _))
    ));
    assert_eq!(fs::read(&a).unwrap(), b"chosen");
    assert_eq!(fs::read(&b).unwrap(), b"other");
    let c = tmp.path().join("c");
    platform::move_new(&a, &c).unwrap();
    assert_eq!(opened_key(&file).unwrap(), key(&c).unwrap());
    let d = tmp.path().join("dir");
    let e = tmp.path().join("taken");
    fs::create_dir(&d).unwrap();
    fs::create_dir(&e).unwrap();
    assert!(platform::move_new(&d, &e).is_err());
    assert!(d.is_dir() && e.is_dir());
}

#[test]
fn removing_a_hard_link_does_not_reassign_the_surviving_name() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.txt");
    let b = tmp.path().join("b.txt");
    fs::write(&a, b"same").unwrap();
    fs::hard_link(&a, &b).unwrap();
    assert_eq!(key(&a).unwrap(), key(&b).unwrap());
    let project = Project::open(tmp.path(), true).unwrap();
    let survivor = || {
        project
            .db
            .query_row("SELECT id FROM nodes WHERE name='b.txt'", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
    };
    let before = survivor();
    fs::remove_file(a).unwrap();
    Scan::start(&project, &project.rid)
        .unwrap()
        .batch(&project, true, |_| Ok(()))
        .unwrap();
    assert_eq!(survivor(), before);
    assert_eq!(project.get(&before).unwrap()["state"], "ok");
}

#[test]
fn a_renamed_alias_does_not_inherit_an_arbitrary_hard_link_owner() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.txt");
    let b = tmp.path().join("b.txt");
    fs::write(&a, b"same").unwrap();
    fs::hard_link(&a, &b).unwrap();
    let project = Project::open(tmp.path(), true).unwrap();
    project
        .db
        .execute(
            "UPDATE nodes SET custom_title='legacy' WHERE parent_id IS NOT NULL",
            [],
        )
        .unwrap();
    fs::remove_file(a).unwrap();
    fs::rename(b, tmp.path().join("c.txt")).unwrap();
    Scan::start(&project, &project.rid)
        .unwrap()
        .batch(&project, true, |_| Ok(()))
        .unwrap();
    let fresh: bool = project
        .db
        .query_row(
            "SELECT custom_title IS NULL FROM nodes WHERE name='c.txt'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(fresh);
}

#[test]
fn copied_index_rekeys_names_and_companions_without_touching_titles() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../contracts/v1/index.sql"))
        .unwrap();
    db.execute_batch("
        INSERT INTO nodes(id,name,name_key,kind,sort_key) VALUES('r','.','.','directory',0);
        INSERT INTO nodes(id,parent_id,name,name_key,kind,sort_key,container,container_key,custom_title)
        VALUES('n','r','Doc.txt','old','text',1,'Docs','folder','legacy');
    ").unwrap();
    let tx = db.unchecked_transaction().unwrap();
    crate::directory::rekey_names(&tx).unwrap();
    tx.commit().unwrap();
    let row: (String, String, String) = db
        .query_row(
            "SELECT name_key,container_key,custom_title FROM nodes WHERE id='n'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (name_key("Doc.txt"), name_key("Docs"), "legacy".into())
    );
}

#[cfg(windows)]
#[test]
fn copied_case_collision_rolls_back_before_rebinding() {
    let tmp = tempdir().unwrap();
    let p = Project::open(tmp.path(), true).unwrap();
    p.db.execute_batch(
        "
        UPDATE nodes SET file_key='unix:1:2';
        INSERT INTO nodes(id,parent_id,name,name_key,kind,sort_key)
          SELECT 'n',root_id,'Test','Test','directory',1 FROM project;
        INSERT INTO nodes(id,parent_id,name,name_key,kind,sort_key)
          SELECT 'm',root_id,'test','test','directory',2 FROM project;
    ",
    )
    .unwrap();
    drop(p);
    assert!(matches!(
        Project::open(tmp.path(), false),
        Err(Fault("NAME_CONFLICT", _))
    ));
    let db = rusqlite::Connection::open(tmp.path().join(".filemind")).unwrap();
    let intact: bool = db.query_row(
        "SELECT count(*)=3 FROM nodes WHERE name_key=name AND (parent_id IS NOT NULL OR file_key='unix:1:2')",
        [], |row| row.get(0)).unwrap();
    assert!(intact);
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        ffi::OsStr,
        os::unix::{ffi::OsStrExt, fs::symlink},
    };

    #[test]
    fn case_sensitive_names_keep_distinct_ids_when_supported() {
        assert_ne!(name_key("A.txt"), name_key("a.txt"));
        let tmp = tempdir().unwrap();
        let upper = tmp.path().join("A.txt");
        let lower = tmp.path().join("a.txt");
        fs::write(&upper, b"A").unwrap();
        let sensitive = !lower.try_exists().unwrap();
        if sensitive {
            fs::write(&lower, b"a").unwrap();
        } else {
            assert!(unique(&lower, false).is_err());
        }
        fs::write(tmp.path().join("trailing."), b"dot").unwrap();
        let p = Project::open(tmp.path(), true).unwrap();
        let count: i64 =
            p.db.query_row(
                "SELECT count(*) FROM nodes WHERE parent_id IS NOT NULL AND name_key=name",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, if sensitive { 3 } else { 2 });
        assert!(key(tmp.path()).unwrap().starts_with("unix:"));
        assert!(matches!(
            Project::open(tmp.path(), false),
            Err(Fault("INDEX_BUSY", _))
        ));
        drop(p);
        Project::open(tmp.path(), false).unwrap();
    }

    #[test]
    fn symlinks_unrepresentable_names_and_special_files_are_incomplete() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let link = root.join("loop");
        symlink(root, &link).unwrap();
        assert!(matches!(
            identity_handle(&link),
            Err(Fault("UNSAFE_LINK", _))
        ));
        assert!(listing(root).incomplete);
        fs::remove_file(link).unwrap();
        for s in [
            OsStr::new("a:b"),
            OsStr::new(r"a\b"),
            OsStr::from_bytes(b"bad\xff"),
        ] {
            let path = root.join(s);
            fs::write(&path, b"external").unwrap();
            let out = listing(root);
            assert!(out.incomplete && out.entries.is_empty());
            fs::remove_file(path).unwrap();
        }
        let _socket = std::os::unix::net::UnixListener::bind(root.join("socket")).unwrap();
        assert!(listing(root).incomplete);
    }

    #[test]
    fn unreadable_child_is_not_reported_as_empty() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let tmp = tempdir().unwrap();
        let child = tmp.path().join("private");
        fs::create_dir(&child).unwrap();
        fs::write(child.join("private.txt"), b"hidden").unwrap();
        let (p, mut scan) = Project::open_with_scan(tmp.path(), true).unwrap();
        let mode = fs::metadata(&child).unwrap().permissions();
        fs::set_permissions(&child, fs::Permissions::from_mode(0)).unwrap();
        let result = scan.batch(&p, false, |_| Ok(()));
        fs::set_permissions(&child, mode).unwrap();
        result.unwrap();
        let status: String =
            p.db.query_row("SELECT scan FROM nodes WHERE name='private'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(status, "incomplete");
    }

    #[test]
    fn linked_index_is_never_opened_for_binding_or_migration() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir(&root).unwrap();
        let foreign = tmp.path().join("foreign");
        fs::write(&foreign, b"unchanged").unwrap();
        symlink(&foreign, root.join(".filemind")).unwrap();
        assert!(matches!(
            Project::open(&root, false),
            Err(Fault("UNSAFE_LINK", _))
        ));
        assert!(Project::open(&root, true).is_err());
        assert_eq!(fs::read(&foreign).unwrap(), b"unchanged");
    }

    #[test]
    fn unavailable_recycler_does_not_delete_or_silently_move() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("chosen");
        fs::write(&path, b"keep").unwrap();
        let failure = Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(matches!(
            platform::check_recycle(&path, failure),
            Err(Fault("TRASH_UNAVAILABLE", _))
        ));
        assert_eq!(fs::read(path).unwrap(), b"keep");
    }

    #[test]
    fn replacing_an_open_file_does_not_retarget_its_handle() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("original");
        fs::write(&path, b"first").unwrap();
        let file = identity_handle(&path).unwrap();
        let old = opened_key(&file).unwrap();
        let replacement = tmp.path().join("other");
        fs::write(&replacement, b"second").unwrap();
        fs::rename(replacement, &path).unwrap();
        assert_ne!(old, key(&path).unwrap());
        assert_eq!(old, opened_key(&file).unwrap());
        assert_eq!(
            key(&path).unwrap(),
            opened_key(&platform::open_read(&path).unwrap()).unwrap()
        );
    }

    #[test]
    fn cross_volume_move_never_copies_then_deletes() {
        use std::os::unix::fs::MetadataExt;
        let Some(other) = std::env::var_os("FILEMIND_TEST_OTHER_VOLUME") else {
            return;
        };
        let tmp = tempdir().unwrap();
        let other = tempfile::tempdir_in(other).unwrap();
        assert_ne!(
            fs::metadata(tmp.path()).unwrap().dev(),
            fs::metadata(other.path()).unwrap().dev()
        );
        let path = tmp.path().join("from");
        let dest = other.path().join("to");
        fs::write(&path, b"keep").unwrap();
        assert!(platform::move_new(&path, &dest).is_err());
        assert_eq!(fs::read(path).unwrap(), b"keep");
        assert!(!dest.try_exists().unwrap());
    }

    #[test]
    fn recently_validated_index_cannot_be_exchanged_before_open() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("project");
        fs::create_dir(&root).unwrap();
        let recent = tmp.path().join("recent.sqlite");
        let p = Project::open(&root, true).unwrap();
        crate::recent_projects::remember(&recent, &p.root, &p.project_id).unwrap();
        drop(p);
        let projects = crate::recent_projects::list(&recent).unwrap();
        let id = projects["projects"][0]["recentId"].as_str().unwrap();
        let (root, pin) = crate::recent_projects::resolve(&recent, id).unwrap();
        let index = root.join(".filemind");
        let old = root.join("original");
        fs::rename(&index, &old).unwrap();
        fs::copy(&old, &index).unwrap();
        assert!(matches!(
            Project::open_pinned(&root, false, &index, Some(&pin)),
            Err(Fault("SOURCE_CHANGED", _))
        ));
    }
}
