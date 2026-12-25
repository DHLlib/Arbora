use super::*;
thread_local! {
    static ON_PUBLISH: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

pub(super) fn after_publish(dest: &Path) {
    if let Some(hook) = ON_PUBLISH.take() {
        hook(dest);
    }
}

struct Fixture {
    project: Project,
    temp: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let temp = tempfile::Builder::new()
        .prefix("filemind-change-safety-")
        .tempdir()
        .unwrap();
    let root = temp.path().join("隔离项目");
    fs::create_dir(&root).unwrap();
    let project = Project::open(&root, true).unwrap();
    Fixture { project, temp }
}

fn create(project: &Project, parent: &str, draft: V) -> String {
    let input = json!({
        "op": "create",
        "parentId": parent,
        "draft": draft,
        "conflict": "fail"
    });
    let plan = project.plan(&input, None).unwrap();
    project.apply(&plan, &id(), |_, _, _| Ok(())).unwrap()
}

fn attach_candidate() -> (Fixture, String, String) {
    let fixture = fixture();
    let project = &fixture.project;
    let link = create(
        project,
        &project.rid,
        json!({"kind":"url","title":"参考资料","url":"https://example.com"}),
    );
    let directory = create(
        project,
        &project.rid,
        json!({"kind":"directory","title":"候选目录"}),
    );
    project
        .db
        .execute("UPDATE nodes SET scan='complete' WHERE id=?", [&directory])
        .unwrap();
    (fixture, link, directory)
}

fn attach_input(link: &str, directory: &str) -> V {
    json!({"op":"attach","nodeId":link,"directoryId":directory})
}

fn assert_repair_required<T>(result: R<T>, context: &str) {
    match result {
        Err(Fault(code, message)) => {
            assert_eq!(code, "REPAIR_REQUIRED", "{context}: {message}")
        }
        Ok(_) => panic!("expected REPAIR_REQUIRED: {context}"),
    }
}

fn directory_state(project: &Project, directory: &str) -> (Option<String>, String, String, i64) {
    project
        .db
        .query_row(
            "SELECT custom_title,index_mode,scan,version FROM nodes WHERE id=?",
            [directory],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
}

fn issue_rows(project: &Project, directory: &str) -> Vec<(String, Option<String>, bool)> {
    let mut statement = project
        .db
        .prepare("SELECT id,node_id,ignored FROM issues WHERE node_id=? ORDER BY id")
        .unwrap();
    statement
        .query_map([directory], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

fn operation_phase(project: &Project, job: &str) -> Option<String> {
    project
        .db
        .query_row("SELECT phase FROM operations WHERE id=?", [job], |row| {
            row.get(0)
        })
        .optional()
        .unwrap()
}

#[test]
fn attach_rejects_unsafe_directory_metadata_at_plan_and_apply_recheck() {
    for case in [
        "customTitle",
        "lazy",
        "entryOnly",
        "unscanned",
        "incomplete",
        "issue",
        "ignoredIssue",
    ] {
        let (fixture, link, directory) = attach_candidate();
        let project = &fixture.project;
        let input = attach_input(&link, &directory);
        let plan = project.plan(&input, None).unwrap();

        match case {
            "customTitle" => {
                project
                    .db
                    .execute(
                        "UPDATE nodes SET custom_title='不能丢失的目录标题' WHERE id=?",
                        [&directory],
                    )
                    .unwrap();
            }
            "lazy" => {
                project
                    .db
                    .execute(
                        "UPDATE nodes SET index_mode='lazy' WHERE id=?",
                        [&directory],
                    )
                    .unwrap();
            }
            "entryOnly" => {
                project
                    .db
                    .execute(
                        "UPDATE nodes SET index_mode='entryOnly',scan='excluded' WHERE id=?",
                        [&directory],
                    )
                    .unwrap();
            }
            "unscanned" | "incomplete" => {
                project
                    .db
                    .execute(
                        "UPDATE nodes SET scan=? WHERE id=?",
                        params![case, directory],
                    )
                    .unwrap();
            }
            "issue" | "ignoredIssue" => {
                project
                    .db
                    .execute(
                        "INSERT INTO issues(id,node_id,part,reason,message,paths_json,ignored)
                         VALUES(?1,?2,'self','inaccessible','保留关联信息','[]',?3)",
                        params![format!("issue-{case}"), directory, case == "ignoredIssue"],
                    )
                    .unwrap();
            }
            _ => unreachable!(),
        }

        let state_before = directory_state(project, &directory);
        let issues_before = issue_rows(project, &directory);
        assert_repair_required(project.plan(&input, None), &format!("plan {case}"));
        assert_repair_required(
            project.apply(&plan, &id(), |_, _, _| Ok(())),
            &format!("apply recheck {case}"),
        );

        assert_eq!(directory_state(project, &directory), state_before, "{case}");
        assert_eq!(issue_rows(project, &directory), issues_before, "{case}");
        let container: Option<String> = project
            .db
            .query_row("SELECT container FROM nodes WHERE id=?", [&link], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(container, None, "{case}");
        assert_eq!(project.path(&directory).unwrap(), plan.to, "{case}");
        assert!(plan.to.is_dir(), "{case}");
    }
}

#[test]
fn attach_allows_complete_full_directory_and_preserves_child_location() {
    let (fixture, link, directory) = attach_candidate();
    let project = &fixture.project;
    let note = create(
        project,
        &directory,
        json!({"kind":"text","title":"阅读笔记","text":"原始内容"}),
    );
    let note_path = project.path(&note).unwrap();
    let input = attach_input(&link, &directory);
    let plan = project.plan(&input, None).unwrap();
    let attached = project.apply(&plan, &id(), |_, _, _| Ok(())).unwrap();

    assert_eq!(attached, link);
    assert_eq!(project.get(&link).unwrap()["container"], "候选目录");
    assert_eq!(project.get(&note).unwrap()["parentId"], link);
    assert_eq!(project.path(&note).unwrap(), note_path);
    assert_eq!(fs::read_to_string(note_path).unwrap(), "原始内容");
    assert!(project.get(&directory).is_err());
}

#[test]
fn create_index_failure_keeps_published_content_and_requires_repair() {
    let fixture = fixture();
    let project = &fixture.project;
    let input = json!({
        "op": "create",
        "parentId": project.rid,
        "draft": {"kind":"text","title":"公开正文","text":"已经公开的内容"},
        "conflict": "fail"
    });
    let plan = project.plan(&input, None).unwrap();
    project
        .db
        .execute_batch(
            "CREATE TEMP TRIGGER fail_node_insert BEFORE INSERT ON nodes BEGIN
             SELECT RAISE(ABORT,'forced index failure');
             END;",
        )
        .unwrap();
    let job = id();
    assert_repair_required(
        project.apply(&plan, &job, |_, _, _| Ok(())),
        "create index failure",
    );

    assert_eq!(fs::read_to_string(&plan.to).unwrap(), "已经公开的内容");
    assert_eq!(
        operation_phase(project, &job).as_deref(),
        Some("needsRepair")
    );
    project
        .db
        .execute_batch("DROP TRIGGER fail_node_insert")
        .unwrap();
    Scan::start(project, &project.rid)
        .unwrap()
        .batch(project, true, |_| Ok(()))
        .unwrap();
    assert_eq!(operation_phase(project, &job), None);
    let issue_count: i64 = project
        .db
        .query_row(
            "SELECT count(*) FROM issues WHERE reason='interrupted'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(issue_count, 0);
}

#[test]
fn import_index_failure_preserves_public_tree_source_and_external_writes() {
    let fixture = fixture();
    let project = &fixture.project;
    let source = fixture.temp.path().join("原始来源");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("保留.txt"), "公开后仍应保留").unwrap();
    fs::write(source.join("替换.txt"), "来源原始内容").unwrap();

    let input = json!({
        "op": "import",
        "parentId": project.rid,
        "indexMode": "full",
        "conflict": "fail"
    });
    let plan = project.plan(&input, Some(source.clone())).unwrap();
    let destination = plan.to.clone();
    project
        .db
        .execute_batch(
            "CREATE TEMP TRIGGER fail_node_insert BEFORE INSERT ON nodes BEGIN
         SELECT RAISE(ABORT,'forced index failure'); END;",
        )
        .unwrap();
    ON_PUBLISH.set(Some(|dest| {
        assert!(dest.join("保留.txt").is_file());
        fs::write(dest.join("替换.txt"), "外部替换内容").unwrap();
        fs::write(dest.join("外部新增.txt"), "外部新增内容").unwrap();
    }));
    let job = id();
    let result = project.apply(&plan, &job, |_, _, _| Ok(()));
    assert_repair_required(result, "import index failure with external writes");
    assert_eq!(
        operation_phase(project, &job).as_deref(),
        Some("needsRepair")
    );
    assert_eq!(
        fs::read_to_string(destination.join("保留.txt")).unwrap(),
        "公开后仍应保留"
    );
    assert_eq!(
        fs::read_to_string(destination.join("替换.txt")).unwrap(),
        "外部替换内容"
    );
    assert_eq!(
        fs::read_to_string(destination.join("外部新增.txt")).unwrap(),
        "外部新增内容"
    );
    assert_eq!(
        fs::read_to_string(source.join("保留.txt")).unwrap(),
        "公开后仍应保留"
    );
    assert_eq!(
        fs::read_to_string(source.join("替换.txt")).unwrap(),
        "来源原始内容"
    );
    assert!(!source.join("外部新增.txt").exists());
}

#[test]
fn interrupted_copy_reports_unpublished_companion_even_after_a_scan() {
    let Fixture { project: p, temp } = fixture();
    let doc = create(
        &p,
        &p.rid,
        json!({"kind":"text","title":"文件","text":"原件"}),
    );
    let note = create(
        &p,
        &doc,
        json!({"kind":"text","title":"笔记","text":"正文"}),
    );
    let target = create(&p, &p.rid, json!({"kind":"directory","title":"目标"}));
    let plan = p
        .plan(
            &json!({"op":"copy","nodeId":doc,"parentId":target,"conflict":"fail"}),
            None,
        )
        .unwrap();
    let job = id();
    ON_PUBLISH.set(Some(|dest| {
        fs::write(dest.with_file_name("文件.txt.files"), "其他程序写入").unwrap();
    }));
    assert_repair_required(
        p.apply(&plan, &job, |_, _, _| Ok(())),
        "partial publication",
    );
    let raw: String =
        p.db.query_row(
            "SELECT steps_json FROM operations WHERE id=?",
            [&job],
            |r| r.get(0),
        )
        .unwrap();
    let log: V = serde_json::from_str(&raw).unwrap();
    assert!(operations::known_steps(&log));
    let staged = format!("{}/companion", log["staging"].as_str().unwrap());
    drop(p);
    let (p, mut scan) = Project::open_with_scan(&temp.path().join("隔离项目"), false).unwrap();
    while !scan.done() {
        scan.batch(&p, false, |_| Ok(())).unwrap();
    }
    assert_eq!(operation_phase(&p, &job).as_deref(), Some("needsRepair"));
    assert!(p
        .issues_page(&json!({"limit":100}))
        .unwrap()
        .to_string()
        .contains(&staged));
    assert_eq!(
        fs::read_to_string(p.root.join(staged).join("笔记.txt")).unwrap(),
        "正文"
    );
    assert_eq!(fs::read_to_string(p.path(&note).unwrap()).unwrap(), "正文");
    assert_eq!(fs::read_to_string(p.path(&doc).unwrap()).unwrap(), "原件");
    assert_eq!(fs::read_to_string(&plan.to).unwrap(), "原件");
    assert_eq!(
        fs::read_to_string(&plan.paired.unwrap().1).unwrap(),
        "其他程序写入"
    );
}
