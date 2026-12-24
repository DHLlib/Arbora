use super::*;

struct Case {
    root: PathBuf,
    job: String,
    doc: String,
    note: String,
    temp: tempfile::TempDir,
}

impl Case {
    fn new() -> (Self, Project) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("项目");
        fs::create_dir(&root).unwrap();
        let p = Project::open(&root, true).unwrap();
        let create = |parent: &str, name: &str| {
            let plan = p
                .plan(
                    &json!({"op":"create","parentId":parent,"conflict":"fail",
                "draft":{"kind":"text","title":name,"text":name}}),
                    None,
                )
                .unwrap();
            p.apply(&plan, &id(), |_, _, _| Ok(())).unwrap()
        };
        let doc = create(&p.rid, "原件");
        let note = create(&doc, "笔记");
        (
            Self {
                root,
                job: id(),
                doc,
                note,
                temp,
            },
            p,
        )
    }

    fn stage(&self) -> PathBuf {
        self.root.join(format!(".filemind-trash-{}", self.job))
    }

    fn interrupted(&self, p: &Project, moved: usize) {
        let file = p.path(&self.doc).unwrap();
        let folder = p.container(&self.doc).unwrap().unwrap();
        let mut log = json!({"op":"trash","nodeId":self.doc,"from":"原件.txt",
            "companionFrom":"原件.txt.files","fromKey":key(&file).unwrap(),
            "companionKey":key(&folder).unwrap(),"baseKey":key(&p.root).unwrap()});
        if moved > 0 {
            fs::create_dir(self.stage()).unwrap();
            log["stageKey"] = json!(key(&self.stage()).unwrap());
            for src in [file, folder].iter().take(moved) {
                move_new(src, &self.stage().join(src.file_name().unwrap())).unwrap();
            }
        }
        p.db.execute("INSERT INTO operations(id,phase,steps_json,updated_at) VALUES(?,'prepared',?,datetime('now'))",
            params![self.job,log.to_string()]).unwrap();
    }

    fn check(&self, p: &Project, phase: Option<&str>, count: usize) {
        let state: Option<String> =
            p.db.query_row(
                "SELECT phase FROM operations WHERE id=?",
                [&self.job],
                |r| r.get(0),
            )
            .optional()
            .unwrap();
        assert_eq!(state.as_deref(), phase);
        let issues: usize =
            p.db.query_row(
                "SELECT count(*) FROM issues WHERE reason='interrupted'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(issues, count);
    }

    fn check_originals(&self, p: &Project) {
        assert_eq!(
            fs::read_to_string(p.path(&self.doc).unwrap()).unwrap(),
            "原件"
        );
        assert_eq!(
            fs::read_to_string(p.path(&self.note).unwrap()).unwrap(),
            "笔记"
        );
        assert_eq!(p.get(&self.note).unwrap()["parentId"], self.doc);
        assert!(!self.stage().exists());
        self.check(p, None, 0);
    }
}

#[test]
fn reopens_before_between_and_after_staging_moves() {
    for moved in 0..=2 {
        let (case, p) = Case::new();
        case.interrupted(&p, moved);
        drop(p);
        for _ in 0..2 {
            let p = Project::open(&case.root, false).unwrap();
            case.check_originals(&p);
        }
    }
}

#[test]
fn occupied_original_stays_separate_until_safe_to_restore() {
    let (case, p) = Case::new();
    case.interrupted(&p, 2);
    drop(p);
    let path = case.root.join("原件.txt");
    fs::write(&path, "外部文件").unwrap();
    for _ in 0..2 {
        let p = Project::open(&case.root, false).unwrap();
        case.check(&p, Some("needsRepair"), 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), "外部文件");
        assert_eq!(
            fs::read_to_string(case.stage().join("原件.txt")).unwrap(),
            "原件"
        );
        assert!(case.stage().join("原件.txt.files/笔记.txt").is_file());
        assert!(p.path(&case.doc).is_err());
        let page = p.issues_page(&json!({"limit":100})).unwrap();
        assert!(page
            .to_string()
            .contains(&format!(".filemind-trash-{}", case.job)));
    }
    fs::rename(&path, case.temp.path().join("外部文件.txt")).unwrap();
    let p = Project::open(&case.root, false).unwrap();
    case.check_originals(&p);
}

#[test]
fn replaced_stage_and_untrusted_path_are_never_restored() {
    for replace in [true, false] {
        let (case, p) = Case::new();
        case.interrupted(&p, 1);
        if replace {
            fs::rename(case.stage(), case.temp.path().join("保留")).unwrap();
            fs::create_dir(case.stage()).unwrap();
            fs::write(case.stage().join("原件.txt"), "陌生文件").unwrap();
        } else {
            p.db.execute("UPDATE operations SET steps_json=json_set(steps_json,'$.from','../outside.txt') WHERE id=?", [&case.job]).unwrap();
        }
        drop(p);
        let p = Project::open(&case.root, false).unwrap();
        case.check(&p, Some("needsRepair"), 1);
        assert!(case.stage().join("原件.txt").is_file());
        assert!(!case.root.join("原件.txt").exists());
        assert!(!case.temp.path().join("outside.txt").exists());
    }
}

#[test]
fn failed_recycle_rolls_back_both_items_and_does_not_delete_extras() {
    for extra in [false, true] {
        let (case, p) = Case::new();
        let plan = p
            .plan(
                &json!({"op":"trash","nodeId":case.doc,"allowProjectBin":extra}),
                None,
            )
            .unwrap();
        let result = p.trash_with(&plan, &case.job, &mut |_, _, _| Ok(()), |stage| {
            if extra {
                fs::write(stage.join("外部新增.txt"), "保留")?;
            }
            err("TRASH_UNAVAILABLE", "模拟回收失败")
        });
        if extra {
            assert!(
                matches!(result, Err(Fault("REPAIR_REQUIRED",ref msg)) if msg.contains("原件已在原位置"))
            );
            case.check(&p, Some("needsRepair"), 1);
            drop(p);
            let p = Project::open(&case.root, false).unwrap();
            case.check(&p, Some("needsRepair"), 1);
            assert!(p
                .issues_page(&json!({"limit":100}))
                .unwrap()
                .to_string()
                .contains("原件已在原位置"));
            assert_eq!(
                fs::read_to_string(case.stage().join("外部新增.txt")).unwrap(),
                "保留"
            );
            move_new(
                &case.stage().join("外部新增.txt"),
                &case.temp.path().join("外部新增.txt"),
            )
            .unwrap();
            drop(p);
            case.check_originals(&Project::open(&case.root, false).unwrap());
        } else {
            assert!(matches!(result, Err(Fault("TRASH_UNAVAILABLE", _))));
            case.check_originals(&p);
        }
    }
}

#[test]
fn opening_before_the_first_move_leaves_an_unverified_stage_alone() {
    let (case, p) = Case::new();
    case.interrupted(&p, 0);
    fs::create_dir(case.stage()).unwrap();
    drop(p);
    let p = Project::open(&case.root, false).unwrap();
    case.check(&p, None, 0);
    assert!(case.stage().is_dir());
    assert_eq!(
        fs::read_to_string(p.path(&case.doc).unwrap()).unwrap(),
        "原件"
    );
}

#[test]
fn interrupted_publication_reports_verified_draft_and_resolves_after_recovery() {
    let (case, p) = Case::new();
    let staging = ".filemind-stage-Hx1234";
    let dir = case.root.join(staging);
    fs::create_dir(&dir).unwrap();
    let draft = dir.join("item");
    fs::write(&draft, "暂存正文").unwrap();
    let log = json!({"op":"create","nodeId":id(),"parentId":p.rid,"to":"稿件.txt",
        "fromKey":key(&draft).unwrap(),"staging":staging});
    p.db.execute("INSERT INTO operations(id,phase,steps_json,updated_at) VALUES(?,'prepared',?,datetime('now'))",
        params![case.job,log.to_string()]).unwrap();
    drop(p);
    let p = Project::open(&case.root, false).unwrap();
    case.check(&p, Some("needsRepair"), 1);
    assert!(p
        .issues_page(&json!({"limit":100}))
        .unwrap()
        .to_string()
        .contains(".filemind-stage-Hx1234/item"));
    assert_eq!(fs::read_to_string(&draft).unwrap(), "暂存正文");
    assert!(!case.root.join("稿件.txt").exists());
    move_new(&draft, &case.root.join("稿件.txt")).unwrap();
    drop(p);
    let p = Project::open(&case.root, false).unwrap();
    case.check(&p, None, 0);
}

#[test]
fn confirmation_does_not_authorize_a_same_name_replacement() {
    let (case, p) = Case::new();
    let plan = p
        .plan(&json!({"op":"trash","nodeId":case.doc}), None)
        .unwrap();
    let path = case.root.join("原件.txt");
    let saved = case.temp.path().join("原件已移走.txt");
    let result = p.trash_with(
        &plan,
        &case.job,
        &mut |_, _, _| {
            move_new(&path, &saved)?;
            fs::write(&path, "另一个文件")?;
            Ok(())
        },
        |_| panic!("不能回收同名替换文件"),
    );
    assert!(matches!(
        result,
        Err(Fault("SOURCE_CHANGED" | "STALE_PLAN", _))
    ));
    assert_eq!(fs::read_to_string(saved).unwrap(), "原件");
    assert_eq!(fs::read_to_string(path).unwrap(), "另一个文件");
}

#[test]
fn copied_index_cannot_rebind_an_interrupted_document() {
    let (case, p) = Case::new();
    case.interrupted(&p, 1);
    drop(p);
    let copy = case.temp.path().join("新项目");
    fs::create_dir(&copy).unwrap();
    fs::copy(case.root.join(".filemind"), copy.join(".filemind")).unwrap();
    fs::write(copy.join("原件.txt"), "其他内容").unwrap();
    for _ in 0..2 {
        let p = Project::open(&copy, false).unwrap();
        case.check(&p, Some("needsRepair"), 1);
        assert!(p.path(&case.doc).is_err());
        assert_eq!(
            fs::read_to_string(copy.join("原件.txt")).unwrap(),
            "其他内容"
        );
        assert_eq!(
            fs::read_to_string(case.stage().join("原件.txt")).unwrap(),
            "原件"
        );
    }
}

#[test]
fn fallback_checks_nested_changes_and_accepts_unchanged_bundle() {
    for changed in [false, true] {
        let (case, p) = Case::new();
        let plan = p
            .plan(
                &json!({"op":"trash","nodeId":case.doc,"allowProjectBin":true}),
                None,
            )
            .unwrap();
        let result = p.trash_with(&plan, &case.job, &mut |_, _, _| Ok(()), |stage| {
            if changed {
                fs::write(stage.join("原件.txt.files/外部.txt"), "保留")?;
            }
            err("TRASH_UNAVAILABLE", "模拟回收失败")
        });
        if changed {
            assert!(matches!(result, Err(Fault("SOURCE_CHANGED", _))));
            case.check_originals(&p);
            assert_eq!(
                fs::read_to_string(case.root.join("原件.txt.files/外部.txt")).unwrap(),
                "保留"
            );
        } else {
            result.unwrap();
            let bundle = p.recycle_dir().unwrap().join(&case.job).join("分支");
            assert_eq!(
                fs::read_to_string(bundle.join("原件.txt.files/笔记.txt")).unwrap(),
                "笔记"
            );
            case.check(&p, None, 0);
            drop(p);
            let p = Project::open(&case.root, false).unwrap();
            case.check(&p, None, 0);
            assert!(!case.root.join("原件.txt").exists());
        }
    }
}

#[test]
fn recycling_a_described_branch_keeps_the_parent_description() {
    let (case, p) = Case::new();
    for (uid, text) in [(&p.rid, "根目录"), (&case.doc, "伴生目录")] {
        let version = p.get(uid).unwrap()["version"].clone();
        p.describe_directory(
            uid,
            &json!({"description":text,"expectedVersion":version,"confirmUpgrade":true}),
        )
        .unwrap();
    }
    let plan = p
        .plan(&json!({"op":"trash","nodeId":case.doc}), None)
        .unwrap();
    let bin = case.temp.path().join("模拟回收站");
    p.trash_with(&plan, &case.job, &mut |_, _, _| Ok(()), |stage| {
        move_new(stage, &bin)
    })
    .unwrap();
    drop(p);
    let p = Project::open(&case.root, false).unwrap();
    assert_eq!(p.directory_info(&p.rid).unwrap()["description"], "根目录");
    let count: i64 =
        p.db.query_row("SELECT count(*) FROM directory_descriptions", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 1);
    assert!(p.get(&case.doc).is_err());
    assert!(bin.join("原件.txt.files/笔记.txt").is_file());
    case.check(&p, None, 0);
}

#[test]
fn recycle_succeeded_but_stage_or_commit_write_failed() {
    for fail in ["diskApplied", "committed"] {
        let (case, p) = Case::new();
        let plan = p
            .plan(&json!({"op":"trash","nodeId":case.doc}), None)
            .unwrap();
        let bin = case.temp.path().join("模拟回收站");
        p.db.execute_batch(&format!(
            "CREATE TEMP TRIGGER fail_stage BEFORE UPDATE OF phase ON operations
            WHEN NEW.phase='{fail}' BEGIN SELECT RAISE(ABORT,'injected'); END;"
        ))
        .unwrap();
        let result = p.trash_with(&plan, &case.job, &mut |_, _, _| Ok(()), |stage| {
            move_new(stage, &bin)
        });
        assert!(matches!(result,Err(Fault("REPAIR_REQUIRED",ref m)) if m.contains("已回收")));
        case.check(&p, Some("needsRepair"), 1);
        drop(p);
        for _ in 0..2 {
            let p = Project::open(&case.root, false).unwrap();
            case.check(&p, Some("needsRepair"), 1);
            assert!(bin.join("原件.txt.files/笔记.txt").is_file());
            assert!(!case.root.join("原件.txt").exists());
        }
        for name in ["原件.txt", "原件.txt.files"] {
            move_new(&bin.join(name), &case.root.join(name)).unwrap();
        }
        let p = Project::open(&case.root, false).unwrap();
        case.check_originals(&p);
    }
}
